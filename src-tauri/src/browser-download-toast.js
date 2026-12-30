// A direct file URL can start downloading before the browser menu mounts.
(() => {
  const root = document.documentElement;
  if (!root) return;
  root.querySelector(":scope > [data-autobackup-download-toast]")?.remove();
  const toast = document.createElement("div");
  toast.setAttribute("data-autobackup-download-toast", "");
  toast.setAttribute("role", "status");
  toast.style.cssText = "all:initial;position:fixed;z-index:2147483647;left:50%;transform:translateX(-50%);" +
    "bottom:calc(24px + env(safe-area-inset-bottom,0px));padding:10px 20px;border-radius:24px;" +
    "background:#17191c;color:white;font:500 15px/1.5 system-ui;box-shadow:0 2px 12px #0003;pointer-events:none";
  root.append(toast);
  toast.textContent = "下载中";
  setTimeout(() => toast.remove(), 2000);
})();
