(() => {
  if (window.top !== window) return;
  function attach() {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "•••";
    button.setAttribute("aria-label", "浏览器操作");
    button.style.cssText = "position:fixed;right:calc(16px + env(safe-area-inset-right, 0px));bottom:calc(16px + env(safe-area-inset-bottom, 0px));z-index:2147483647;padding:0;width:__DOT_SIZE__px;height:__DOT_SIZE__px;border:0;border-radius:50%;color:white;text-shadow:0 1px 3px black;background:__DOT_COLOR__;font:600 15px system-ui;cursor:pointer;touch-action:none;user-select:none";
    window.addEventListener("autobackup-dot", ({detail}) => {
      if (!detail || !/^#[a-f0-9]{6}$/i.test(detail.color) || !Number.isInteger(detail.size) ||
          detail.size < 44 || detail.size > 88) return;
      button.style.backgroundColor = detail.color;
      button.style.width = button.style.height = detail.size + "px";
      if (button.style.left) move(button.offsetLeft, button.offsetTop);
    });
    let start;
    let dragged = false;
    function move(x, y) {
      button.style.right = "auto";
      button.style.bottom = "auto";
      button.style.left = Math.max(0, Math.min(innerWidth - button.offsetWidth, x)) + "px";
      button.style.top = Math.max(0, Math.min(innerHeight - button.offsetHeight, y)) + "px";
    }
    button.onpointerdown = event => {
      if (!event.isPrimary) return;
      button.setPointerCapture(event.pointerId);
      start = { x: event.clientX, y: event.clientY, left: button.offsetLeft, top: button.offsetTop };
      dragged = false;
    };
    button.onpointermove = event => {
      if (!start || !button.hasPointerCapture(event.pointerId)) return;
      const dx = event.clientX - start.x;
      const dy = event.clientY - start.y;
      if (Math.hypot(dx, dy) > 6) dragged = true;
      if (dragged) move(start.left + dx, start.top + dy);
    };
    button.onlostpointercapture = () => { start = undefined; };
    const panel = document.createElement("dialog");
    panel.style.cssText = "width:min(410px,84vw);border:none;border-radius:20px;background:white;color:#125440;padding:20px";
    const root = document.createElement("div");
    panel.append(root);
    const menu = root.attachShadow({mode:"closed"});
    const heading = document.createElement("strong");
    heading.textContent = "浏览器操作";
    const input = document.createElement("input");
    input.setAttribute("aria-label", "网址");
    input.style.cssText = "display:block;width:100%;box-sizing:border-box;margin:14px 0;padding:12px;border-radius:12px;border:1px solid #abcac0;font-size:16px";
    menu.append(heading, input);
    function go() {
      const raw = input.value.trim();
      try {
        const url = new URL(raw.includes("://") ? raw : "https://" + raw);
        if (!["https:", "http:"].includes(url.protocol) || url.username || url.password) throw Error();
        location.assign(url.href);
        panel.close();
      } catch { input.setCustomValidity("请输入有效的 HTTP 或 HTTPS 网址"); input.reportValidity(); }
    }
    input.oninput = () => input.setCustomValidity("");
    input.onkeydown = e => { if (e.key === "Enter") go(); };
    for (const [title, action] of [
      ["前往", go], ["后退", () => history.back()], ["前进", () => history.forward()],
      ["刷新", () => location.reload()], ["全部功能与设置", () => location.assign("https://tools.autobackup.invalid/")], ["退出浏览器", () => location.assign("https://exit.autobackup.invalid/")], ["收起", () => {}]
    ]) {
      const item = document.createElement("button");
      item.textContent = title;
      item.style.cssText = "border:none;border-radius:12px;padding:12px;margin:3px;background:#125440;color:white;cursor:pointer";
      item.onclick = () => { if (action !== go) panel.close(); action(); };
      menu.append(item);
    }
    document.documentElement.append(panel);
    button.onclick = event => {
      if (dragged && event.detail !== 0) return;
      input.value = location.href;
      input.setCustomValidity("");
      panel.showModal();
      input.select();
    };
    window.addEventListener("resize", () => move(button.offsetLeft, button.offsetTop));
    document.documentElement.appendChild(button);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", attach, { once: true });
  else attach();
})();
