<script setup lang="ts">
import { ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
const portal = "https://pan.baidu.com/union";
const error = ref(false);
async function visit() {
  error.value = false;
  try { await invoke("open_browser", {address: portal}); }
  catch { error.value = true; }
}
</script>
<template>
  <details class="help">
    <summary>使用帮助 · 百度网盘权限申请</summary>
    <h3>第一次连接</h3>
    <ol>
      <li>用百度账号登录百度网盘开放平台，按提示注册开发者、完成认证，在控制台创建应用。已有应用可直接进入应用详情。</li>
      <li>在应用权限中确认文件列表、文件信息、下载和上传能力。若需申请，说明自用备份、浏览和原文件播放用途，按页面要求提交审核。能否访问根目录以百度实际开放范围为准。</li>
      <li>在控制台查看 App Key 和 Secret Key，填入下方连接表单。网盘应用目录名填「我的应用数据」下对应的产品名。密钥为明文输入，请勿分享截图或授权码。</li>
      <li>点「获取设备授权码」→「打开百度授权页」，登录要备份的账号，填写设备码并同意授权。关闭授权页，等待顶部显示「网盘已连接」。设备码模式无需填写回调网址。</li>
    </ol>
    <button @click="visit">打开百度网盘开放平台 ↗</button>
    <p>{{ error ? "请复制到浏览器打开 " : "" }}https://pan.baidu.com/union</p>
    <h3>浏览和下载</h3>
    <p>点「网盘」进入全部文件。点文件夹进入，左上角返回上一级，列表底部可加载更多。点图片预览，点视频播放并选择倍速。点「下载」保存原件，Android 下载后选择保存位置。</p>
    <p>若只能看到部分文件，请核对账号、应用权限和授权范围。权限变更后请先妥善保存密钥，再断开并重新授权。断开会清除本机密钥和令牌。预览使用原文件流量，设备不支持的格式请下载后用本机播放器打开。</p>
    <h3>备份与恢复</h3>
    <p>Android 在「相册备份」授予照片或文件夹访问权限，勾选范围后扫描并上传，也可单独选择文件。开启自动备份并允许后台运行，系统会按约一小时的间隔调度。设置中可恢复本地配置，连接后可预览并恢复云端配置。云端配置不含登录凭据。</p>
    <h3>其他功能</h3>
    <p>同一局域网内打开「局域网互传」，设置用户名、发现并配对设备，按需开启共享。点「浏览器」使用浮动菜单修改网址或管理书签。更新前可在设置中检查升级。</p>
  </details>
</template>
<style scoped>
.help { background:white; border:1px solid var(--border); border-radius:16px; padding:14px 18px; margin-bottom:14px; line-height:1.7; color:var(--muted); font-size:14px; overflow-wrap:anywhere; }
summary,h3 { font-weight:700; color:var(--green); font-size:16px; cursor:pointer; }
ol { padding-left:20px; }
li { margin-bottom:10px; }
button { border:0; border-radius:12px; min-height:44px; padding:10px 14px; color:white; background:var(--green); cursor:pointer; }
</style>
