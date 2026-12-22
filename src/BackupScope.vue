<template>
  <details>
    <summary>配置备份内容（7 项）</summary>
    <ul>
      <li>百度网盘授权方式</li>
      <li>局域网用户名</li>
      <li>历史设备名称和内网 IP</li>
      <li>浏览器首页完整网址</li>
      <li>全部书签的名称、分类和网址</li>
      <li>浏览器 UA 模式和自定义 UA</li>
      <li>浏览器小圆点颜色和大小</li>
    </ul>
  </details>
  <small>网盘 JSON 明文保存完整网址（含查询参数）和自定义 UA，请勿填入私密信息。备份不含应用密钥或登录令牌。</small>
</template>
<style scoped>
summary { cursor: pointer; font-weight: 600; padding-block: 10px; }
ul { padding-inline-start: 1.4em; line-height: 1.8; overflow-wrap: anywhere; }
</style>
