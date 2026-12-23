// @vitest-environment jsdom
import { it, expect, vi, afterEach } from "vitest";
import { mount, flushPromises, enableAutoUnmount } from "@vue/test-utils";
import Files from "../src/FileBackup.vue";
import Drive from "../src/Drive.vue";
import { invoke } from "../src/diagnostics";

vi.mock("../src/diagnostics", () => ({
  invoke: vi.fn(), record: vi.fn(), convertFileSrc: ticket => "drive://localhost/" + ticket
}));
enableAutoUnmount(afterEach);
async function render() {
  invoke.mockReset().mockImplementation(async (key,args) => {
    if (key === "drive_list") return {items:["a.JPG","video.mp4","folder.png","b.webp "].map((name,i) =>
      ({name,id:String(i),folder:i===2,size:100})), more:false};
    if (key === "drive_preview") return {ticket:args.id,url:"http://127.0.0.1:9999/"+args.id};
  });
  const v=mount(Drive);
  await flushPromises();
  await v.get(".gallery").trigger("click");
  await flushPromises();
  return v;
}
it("只显示当前图片，缩放、方向键切换与返回均释放正确的预览",async()=>{
  const v=await render();
  expect(v.get(".photo-nav").text()).toContain("1 / 2");
  expect(v.get("img").attributes("alt")).toBe("a.JPG");
  await v.get("img").trigger("load");
  await v.get('[aria-label="放大"]').trigger("click");
  expect(v.get(".zoom").text()).toContain("150%");
  await v.get('[role="dialog"]').trigger("keydown",{key:"ArrowRight"});
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("drive_close",{ticket:"0"});
  expect(v.get("img").attributes("alt")).toBe("b.webp ");
  await v.get("img").trigger("load");
  expect(v.get(".zoom").text()).toContain("100%");
  expect(v.get(".photo-nav button:last-child").element.disabled).toBe(true);
  expect(v.vm.back()).toBe(true);
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("drive_close",{ticket:"3"});
  expect(v.find("img").exists()).toBe(false);
});
it("缩放后拖动不切图，还原后可滑动切换",async()=>{
  const v=await render();
  const stage=v.get(".photo-stage");
  stage.element.setPointerCapture = vi.fn();
  async function swipe(){
    await stage.trigger("pointerdown",{pointerId:1,button:0,clientX:180,clientY:40});
    await stage.trigger("pointerup",{pointerId:1,button:0,clientX:20,clientY:38});
    await flushPromises();
  }
  await stage.trigger("dblclick");
  await swipe();
  expect(v.get("img").attributes("alt")).toBe("a.JPG");
  await stage.trigger("dblclick");
  await swipe();
  expect(v.get("img").attributes("alt")).toBe("b.webp ");
});
it("图片加载异常切换备用地址，失败后仍可浏览下一张",async()=>{
  const v=await render();
  await v.get("img").trigger("error");
  expect(v.get("img").attributes("src")).toBe("drive://localhost/0");
  await v.get("img").trigger("error");
  expect(v.text()).toContain("重试预览");
  await v.get(".photo-nav button:last-child").trigger("click");
  await flushPromises();
  expect(v.get("img").attributes("alt")).toBe("b.webp ");
});

it("备份列表预览使用实际应用目录，返回后保留图片分类",async()=>{
  invoke.mockReset().mockImplementation(async key => {
    if(key === "list_file_backups") return {files:[{id:"77",name:"假期.jpg",size:1200}],has_more:false};
    if(key === "drive_preview") return "seed";
  });
  const v=mount(Files,{props:{folder:"My Photos"}});
  await flushPromises();
  await v.findAll("button").find(b=>b.text()==="查看网盘备份").trigger("click");
  await flushPromises();
  await v.get('[aria-label="打开图片文件夹"]').trigger("click");
  await v.get('[aria-label="预览 假期.jpg"]').trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("drive_preview",{directory:"/apps/My Photos",id:"77"});
  expect(v.get("img").attributes("alt")).toBe("假期.jpg");
  expect(v.vm.back()).toBe(true);
  await flushPromises();
  expect(v.find("img").exists()).toBe(false);
  expect(v.get(".crumb").text()).toContain("图片");
});
