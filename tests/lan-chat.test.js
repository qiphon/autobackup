// @vitest-environment jsdom
import { it, expect, vi } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import LanChat from "../src/LanChat.vue";
import { invoke } from "../src/diagnostics";
vi.mock("../src/diagnostics",()=>({invoke:vi.fn()}));
it("shows incoming text safely and keeps a failed draft for retry",async()=>{
  invoke.mockResolvedValueOnce([{mine:false,text:"<img>"}]).mockRejectedValueOnce("连接中断")
    .mockResolvedValueOnce(undefined).mockResolvedValueOnce([{mine:true,text:"你好"}]);
  const view=mount(LanChat,{props:{link:"a",name:"Mac"}});
  await flushPromises();
  expect(view.get("[role=log]").text()).toContain("<img>");
  expect(view.find("img").exists()).toBe(false);
  await view.get("textarea").setValue("你好");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(view.get("textarea").element.value).toBe("你好");
  expect(view.get("[role=alert]").text()).toBe("连接中断");
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("lan_send_message",{link:"a",text:"你好"});
  expect(view.get("textarea").element.value).toBe("");
  expect(view.get(".mine").text()).toContain("你好");
  view.unmount();
});
