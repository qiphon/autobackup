<template>
  <main>
    <header>
      <h1>AutoBackup</h1>
      <p>百度网盘相册备份</p>
    </header>

    <section aria-labelledby="status-heading">
      <h2 id="status-heading">备份状态</h2>
      <p class="status">尚未启用</p>
      <p>此构建用于验证 Android 应用启动。百度网盘登录和相册同步尚未接入界面。</p>
    </section>
  </main>
</template>

<style>
:root {
  font-family: system-ui, sans-serif;
  color: #14283b;
  background: #eff4f8;
  color-scheme: light;
}

body {
  margin: 0;
}

main {
  box-sizing: border-box;
  max-width: 38rem;
  margin-inline: auto;
  padding: max(2rem, env(safe-area-inset-top)) 1.25rem 2rem;
}

header {
  margin-bottom: 2rem;
}

h1,
h2 {
  margin: 0;
}

h2 {
  font-size: 1rem;
}

p {
  color: #485b6e;
  line-height: 1.6;
  margin-bottom: 0;
}

section {
  padding: 1.5rem;
  background: white;
  border: 1px solid #dce6ee;
  border-radius: 1rem;
}

.status {
  font-size: 1.55rem;
  font-weight: 700;
  color: #14283b;
}
</style>
