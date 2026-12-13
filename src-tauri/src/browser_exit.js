(() => {
  if (window.top !== window) return;
  function attach() {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "退出浏览器";
    button.style.cssText = "position:fixed;right:calc(16px + env(safe-area-inset-right, 0px));bottom:calc(16px + env(safe-area-inset-bottom, 0px));z-index:2147483647;padding:12px 18px;border:0;border-radius:24px;color:white;background:#125440;font:600 15px system-ui;cursor:pointer;touch-action:none;user-select:none";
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
    button.onclick = event => {
      if (!dragged || event.detail === 0) location.assign("https://exit.autobackup.invalid/");
    };
    window.addEventListener("resize", () => move(button.offsetLeft, button.offsetTop));
    document.documentElement.appendChild(button);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", attach, { once: true });
  else attach();
})();
