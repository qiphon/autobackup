// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import LanSharing from "../src/LanSharing.vue";
import LanChat from "../src/LanChat.vue";

vi.mock("@tauri-apps/api/core", () => ({invoke:vi.fn(), Channel:class {}}));
let view;
const peer = {link:"A", name:"Mac"};
const rows = (revision, ...texts) => ({revision, reset:false, items:texts.map(text => ({mine:false, text}))});
const calls = name => invoke.mock.calls.filter(([command]) => name === command).map(([,args]) => args);
beforeEach(() => vi.useFakeTimers({toFake:["setInterval","clearInterval"]}));
afterEach(() => { view?.unmount(); invoke.mockReset(); vi.useRealTimers(); });

it("uses revision cursors, including identical messages, history gaps and inactive peers", async () => {
  invoke.mockResolvedValueOnce(rows(1, "one"));
  view = mount(LanChat, {props:{...peer,stamp:[1,1]}});
  await flushPromises();
  await view.setProps({active:false,stamp:[2,2]});
  await vi.advanceTimersByTimeAsync(60000);
  expect(calls("lan_messages")).toHaveLength(1);
  expect(view.emitted("unread").at(-1)).toEqual([true]);
  invoke.mockResolvedValueOnce(rows(2, "one"));
  await view.setProps({active:true});
  await flushPromises();
  expect(calls("lan_messages").at(-1)).toEqual({link:"A",after:1});
  expect(view.findAll(".bubble")).toHaveLength(2);
  invoke.mockResolvedValueOnce({...rows(105, "replacement"),reset:true});
  await view.setProps({stamp:[105,105]});
  await flushPromises();
  expect(view.findAll(".bubble")).toHaveLength(1);
  expect(view.text()).toContain("replacement");
});

for (const count of [1,4]) it(`skips full histories for ${count} idle chats across a minute`, async () => {
  const connections=Array.from({length:count},(_,i)=>({...peer,link:String(i)}));
  const snapshot={
    enabled:true,devices:[],connections,clipboard:null,browser_code:"test",browser_revision:100,
    message_versions:Object.fromEntries(connections.map(c => [c.link,[100,100]])),
  };
  invoke.mockImplementation(async (cmd,args) => {
    if (cmd === "lan_sharing_status") return structuredClone({...snapshot,browser_delta:!!args});
    if (cmd === "screen_platform") return "macos";
    if (cmd === "lan_messages") return rows(100,...Array(100).fill("图".repeat(100)));
    return null;
  });
  view=mount(LanSharing);
  await flushPromises();
  expect(calls("lan_messages")).toHaveLength(1);
  invoke.mockClear();
  await vi.advanceTimersByTimeAsync(60000);
  expect(calls("lan_messages")).toHaveLength(0);
  expect(calls("lan_sharing_status")).toHaveLength(33);
  expect(calls("lan_sharing_status").at(-1)).toEqual({browserCode:"test",after:100});
});
