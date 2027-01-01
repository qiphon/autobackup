<script setup lang="ts">
import { television } from "./tvNavigation";
import InlineDetails from "./InlineDetails.vue";
import { BookOpen } from "@lucide/vue";
import { ref } from "vue";
import { invoke } from "./diagnostics";
const portal = "https://pan.baidu.com/union";
const error = ref(false);
async function visit() {
  error.value = false;
  try { await invoke("open_browser", {address: portal}); }
  catch { error.value = true; }
}
</script>
<template>
  <InlineDetails class="help">
    <template #title><span class="panel-icon"><BookOpen :size="19" /></span>使用帮助 · 百度网盘权限申请</template>
    <h3>第一次连接</h3>
    <ol :tabindex="television ? 0 : undefined" data-tv-scroll aria-label="第一次连接">
      <li>用百度账号登录百度网盘开放平台，按提示注册开发者、完成认证，在控制台创建应用。已有应用可直接进入应用详情。</li>
      <li>在应用权限中确认文件列表、文件信息、下载、上传和文件管理能力。若需申请，说明自用备份、浏览和原文件播放用途，按页面要求提交审核。能否访问根目录以百度实际开放范围为准。</li>
      <li>在控制台查看 App Key 和 Secret Key，填入「百度网盘」面板的连接表单。网盘备份目录以「我的应用数据」下的产品名开头，可填 autobackup/aaa。配置、文件和相册备份会自动创建缺少的目录。密钥为明文输入，请勿分享截图或授权码。</li>
      <li>点「获取设备授权码」→「复制验证码并打开授权页」，在应用内浏览器登录要备份的账号，粘贴验证码并同意授权。退出浏览器返回，等待顶部显示「网盘已连接」。设备码模式无需填写回调网址。</li>
    </ol>
    <button @click="visit">打开百度网盘开放平台 ↗</button>
    <p>{{ error ? "请复制到浏览器打开 " : "" }}https://pan.baidu.com/union</p>
    <div :tabindex="television ? 0 : undefined" data-tv-scroll role="region" aria-label="使用帮助">
      <template v-if="television">
        <h3>电视遥控器</h3>
        <p>用方向键移动焦点，按确定操作。选中下拉列表后，按确定开始选择，用方向键切换，再按确定保存或按返回取消。在文本和日志中可用方向键滚动。</p>
        <p>选中照片后按确定放大或还原，快进和快退键可逐级调节倍率。放大后用方向键查看边角，还原后用左右键切换相邻的网盘照片。</p>
        <p>远程触控板默认用方向键操作本机。选择转发后，方向键和确定键会控制对方，按返回恢复本机操作。</p>
        <p>想开机看直播，在「电视模式」里选择启动页「央视频直播」，再选「设为默认桌面」并在系统中确认。按主页键检查能否进入 AutoBackup。</p>
        <p>首次启用电视模式时，应用默认登记开机广播。部分电视限制后台启动。若无法更改默认桌面，可在「应用设置」或「电视系统设置」中允许 AutoBackup 自启动。</p>
        <p>识别到小米或 Redmi 电视后，默认开启待机恢复，开机延迟为 3 秒。若直播启动太早，可改为 5 秒。作为默认桌面时，延迟只影响启动页。</p>
        <p>遥控器唤醒电视不会触发开机广播。普通待机恢复要求 AutoBackup 在待机前处于前台，且应用进程仍在运行。</p>
        <p>如需在应用被系统回收后恢复直播，请在「电视模式」开启「央视频增强恢复」，再点「打开无障碍设置」，单独开启「AutoBackup 电视直播恢复」。无需开启远程控制。返回后点「重新检查」，确认服务已连接。</p>
        <p>增强恢复会将启动页改为央视频直播，即使待机前在使用其他应用也会尝试恢复。可分别切换开机广播和待机恢复。要撤销授权，请先在无障碍设置里关闭该服务，再关闭增强恢复。</p>
        <p>强行停止应用或系统阻止重新连接服务时，可能无法自动播放。请分别测试开机和待机唤醒，再刷新「启动诊断」查看记录。</p>
        <p>电视模式下，内置浏览器使用电脑端 UA 和桌面视口。直播全屏时按上下键或频道加减键换台，按确定播放或暂停，按返回退出全屏。</p>
        <p>网盘和共享视频全屏时，按确定播放或暂停，左右键每次快退或快进 10 秒。先按返回退出全屏，再按一次关闭预览。观看投屏或摄像头时，按确定也能退出全屏。</p>
      </template>
      <h3>浏览和下载</h3>
      <p>点「网盘」进入全部文件。点文件夹进入，左上角返回上一级，列表底部可加载更多。点图片预览，点音频或视频即可边缓冲边播放，也可以拖动进度或选择倍速。缓冲超时后，点「重试播放」重新获取链接。在线播放不会保存完整副本。按系统返回键会先关闭预览，再逐级返回上级目录，到根目录后会提示确认退出。点「下载」保存原件，Android 下载后选择保存位置。</p>
      <p>点目录顶部的文件夹加号新建文件夹。点文件或文件夹右侧的「更多操作」可复制、移动、重命名或删除。复制和移动时，进入目标文件夹再确认。同目录复制可以修改副本名，同名项目不会被覆盖。删除网盘文件夹会一并删除里面的内容，本机原件会保留。</p>
      <p>若只能看到部分文件，请核对账号、应用权限和授权范围。权限变更后请先妥善保存密钥，再断开并重新授权。断开会清除本机密钥和令牌。预览使用原文件流量，设备不支持的格式请下载后用本机播放器打开。</p>
      <p>网络较慢时，可将「视频画质」选为「流畅 480p」，将「图片画质」选为「快速缩略图」。若网盘不提供相应预览，会尝试原画或原图。TXT、JSON、源代码等文本可查看前 1 MiB，可切换自动换行，完整的小型 JSON 可格式化。下载仍保存原文件。</p>
      <h3>备份与恢复</h3>
      <p>Mac 连接网盘后，在「文件备份」点「选择文件夹」，核对本机和网盘路径，再点「开启自动备份」。应用运行期间每小时检查，退出后暂停，重新打开后补查。断开连接会清除本机的文件夹选择和上传记录。</p>
      <p>Android 在「相册备份」授予照片或文件夹访问权限，勾选范围后扫描并上传，也可单独选择文件。开启自动备份并允许后台运行，系统会按约一小时的间隔调度。设置中可恢复本地配置，连接后可预览并恢复云端配置。云端配置不含登录凭据。</p>
      <h3>局域网摄像头</h3>
      <p>在「局域网互传 → 局域网摄像头」点「搜索摄像头」。选择已开启 ONVIF 的设备，核对 IP 后按需填写账号和密码，点「播放」。若组播不可用，可手动输入摄像头的 ONVIF 服务地址或 RTSP 视频流地址。建议使用 H.264 子码流。</p>
      <h3>其他功能</h3>
      <p>同一局域网内打开「局域网互传」，设置用户名、发现并配对设备，按需开启共享。点「浏览器」使用浮动菜单修改网址或管理书签。更新前可在设置中检查升级。</p>
    </div>
  </InlineDetails>
</template>

<style scoped>
.help { padding-block: 0; }
.help [data-tv-scroll][tabindex] { overflow: auto; max-height: 64vh; font-size: 1rem; }
.help :deep(.inline-title) { font-size: 16px; min-height: 66px; gap: 12px; }
h3 { margin-block: 16px 8px; }
ol { padding-left: 20px; color: var(--muted-foreground); font-size: 14px; }
li, p { margin-block: 8px; }
p:last-child { margin-bottom: 20px; }
</style>
