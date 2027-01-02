import { reasonFor, type Reason } from "./operationLog";

// Native errors are sanitized before crossing IPC. Only explicitly transient
// transport failures may cause an automatic attempt with a remembered login.
export function cameraFailure(message: string): { reason: Reason; retry: boolean } {
  if (/^摄像头拒绝访问/.test(message)) return {reason:"auth", retry:false};
  if (/^无法连接 ONVIF/.test(message)) return {reason:"onvif", retry:true};
  if (/^无法(打开|建立|启动) RTSP/.test(message)) return {reason:"rtspSetup", retry:true};
  if (/^(RTSP 会话|视频流传输异常)/.test(message)) return {reason:"rtspRead", retry:true};
  if (/^(视频流已断开|网络已断开|播放已停止)/.test(message)) return {reason:"offline", retry:true};
  if (/^(连接摄像头超时|等待画面超时)/.test(message)) return {reason:"timeout", retry:true};
  return {reason:reasonFor(message),retry:false};
}

export function retrySeconds(attempt: number) {
  const seconds = [1, 2, 4, 8, 15, 30];
  return seconds[Math.min(attempt - 1, seconds.length - 1)];
}
