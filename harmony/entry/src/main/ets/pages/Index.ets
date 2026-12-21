import { BusinessError } from '@kit.BasicServicesKit';
import { asset } from '@kit.AssetStoreKit';
import { webview } from '@kit.ArkWeb';
import { common } from '@kit.AbilityKit';
import { http } from '@kit.NetworkKit';
import { picker, fileIo as fs } from '@kit.CoreFileKit';
import { util, buffer } from '@kit.ArkTS';
import { cryptoFramework } from '@kit.CryptoArchitectureKit';

const CHUNK = 4 * 1024 * 1024;
interface Args {
  url: string;
  userAgent?: string;
  mode: string;
  name: string;
  index: number;
  size: number;
  append: boolean;
  body?: string;
  text?: string;
  part?: number;
}
interface Selection { index: number; name: string }
interface Hashes { hashes: string[]; size: number }
interface Picked { items: Selection[]; cancelled: boolean }

class Bridge {
  private controller: webview.WebviewController;
  private context: common.UIAbilityContext;
  private sources: string[] = [];
  private openPage: (url: string, ua: string) => void;
  constructor(controller: webview.WebviewController, context: common.UIAbilityContext, openPage: (url: string, ua: string) => void) {
    this.openPage = openPage;
    this.controller = controller;
    this.context = context;
  }

  call(id: number, action: string, payload: string): void {
    this.perform(action, JSON.parse(payload) as Args).then((value: Object) => {
      this.reply(id, true, value);
    }).catch(() => this.reply(id, false, '操作未完成，请检查网络、文件权限或重新选择文件'));
  }

  private reply(id: number, ok: boolean, data: Object): void {
    this.controller.runJavaScript('globalThis.completeNative(' + JSON.stringify(id) + ',' +
      JSON.stringify(ok) + ',' + JSON.stringify(data) + ')').catch(() => {});
  }

  private async pick(a: Args): Promise<Picked> {
    let options = new picker.DocumentSelectOptions();
    options.maxSelectNumber = a.mode === 'single' ? 1 : 100;
    if (a.mode === 'folder') options.selectMode = picker.DocumentSelectMode.FOLDER;
    if (a.mode === 'images') options.fileSuffixFilters = ['图片|.jpg,.jpeg,.png,.webp,.heic'];
    if (a.mode === 'videos') options.fileSuffixFilters = ['视频|.mp4,.mov,.mkv,.webm'];
    let paths = await new picker.DocumentViewPicker(this.context).select(options);
    if (a.mode === 'folder' && paths.length > 0) {
      const root = paths[0];
      paths = [];
      for (const child of await fs.listFile(root)) {
        const path = root + '/' + encodeURIComponent(child);
        if ((await fs.stat(path)).isFile()) paths.push(path);
      }
    }
    const items: Selection[] = [];
    if (paths.length > 0 && !a.append) this.sources = [];
    for (const path of paths) {
      const index = this.sources.push(path) - 1;
      items.push({ index: index, name: decodeURIComponent(path.substring(path.lastIndexOf('/') + 1)) });
    }
    return { items: items, cancelled: paths.length === 0 };
  }

  private async block(a: Args, part: number): Promise<Uint8Array> {
    if (a.text !== undefined) return new Uint8Array(buffer.from(a.text, 'utf-8'));
    const file = await fs.open(this.sources[a.index], fs.OpenMode.READ_ONLY);
    try {
      const offset = part * CHUNK;
      const length = Math.min(CHUNK, (await fs.stat(file.fd)).size - offset);
      const bytes = new ArrayBuffer(length);
      if (await fs.read(file.fd, bytes, { offset: offset, length: length }) !== length) throw new Error('read');
      return new Uint8Array(bytes);
    } finally { await fs.close(file); }
  }

  private async hash(a: Args): Promise<Hashes> {
    const size = a.text !== undefined ? buffer.from(a.text, 'utf-8').length :
      (await fs.stat(this.sources[a.index])).size;
    if (size < 1 || size > CHUNK * 1024) throw new Error('size');
    const hashes: string[] = [];
    for (let part = 0; part * CHUNK < size; part++) {
      const md = cryptoFramework.createMd('MD5');
      await md.update({ data: await this.block(a, part) });
      hashes.push(buffer.from((await md.digest()).data).toString('hex'));
    }
    return { size: size, hashes: hashes };
  }

  private async request(a: Args, save: boolean): Promise<Object> {
    if (!/^https:\/\/(openapi|pan|d\.pcs)\.baidu\.com\//.test(a.url)) throw new Error('origin');
    let body: string | ArrayBuffer = a.body ?? '';
    let type = 'application/x-www-form-urlencoded';
    if (a.part !== undefined) {
      const boundary = util.generateRandomUUID();
      type = 'multipart/form-data; boundary=' + boundary;
      const head = buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="file"; filename="part"\r\nContent-Type: application/octet-stream\r\n\r\n');
      const tail = buffer.from('\r\n--' + boundary + '--\r\n');
      const data = await this.block(a, a.part);
      const bytes = new Uint8Array(head.length + data.length + tail.length);
      bytes.set(head); bytes.set(data, head.length); bytes.set(tail, head.length + data.length);
      body = bytes.buffer;
    }
    const client = http.createHttp();
    try {
      const options: http.HttpRequestOptions = {
        method: body === '' ? http.RequestMethod.GET : http.RequestMethod.POST,
        header: { 'User-Agent': 'pan.baidu.com', 'Content-Type': type },
        expectDataType: save ? http.HttpDataType.ARRAY_BUFFER : http.HttpDataType.STRING,
        usingCache: false, readTimeout: 60000
      };
      if (body !== '') options.extraData = body;
      if (save) return await this.save(client, a, options);
      const result = await client.request(a.url, options);
      if (result.responseCode !== 200) throw new Error('http');
      return result.result;
    } finally { client.destroy(); }
  }

  private async save(client: http.HttpRequest, a: Args, options: http.HttpRequestOptions): Promise<boolean> {
    const config = new picker.DocumentSaveOptions();
    config.newFileNames = [a.name.replace(/[\\/]/g, '_')];
    const paths = await new picker.DocumentViewPicker(this.context).save(config);
    if (!paths.length) return false;
    const file = await fs.open(paths[0], fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
    let count = 0;
    let failed = false;
    try {
      client.on('dataReceive', (bytes: ArrayBuffer) => {
        if (failed) return;
        try {
          const n = fs.writeSync(file.fd, bytes);
          count += n;
          failed = n !== bytes.byteLength;
        } catch { failed = true; }
      });
      const status = await client.requestInStream(a.url, options);
      if (status !== 200 || failed || count !== a.size) throw new Error('download');
      return true;
    } catch {
      fs.truncateSync(file.fd, 0);
      throw new Error('download');
    } finally { await fs.close(file); }
  }

  private async perform(action: string, a: Args): Promise<Object> {
    switch (action) {
      case 'credentials': {
        const attrs: asset.AssetMap = new Map();
        attrs.set(asset.Tag.ALIAS, new Uint8Array(buffer.from('autobackup.baidu')));
        if (a.text !== undefined) {
          attrs.set(asset.Tag.SECRET, new Uint8Array(buffer.from(a.text)));
          attrs.set(asset.Tag.CONFLICT_RESOLUTION, asset.ConflictResolution.OVERWRITE);
          await asset.add(attrs);
          return true;
        }
        attrs.set(asset.Tag.RETURN_TYPE, asset.ReturnType.ALL);
        try {
          const records = await asset.query(attrs);
          if (!records.length) return '{}';
          return buffer.from(records[0].get(asset.Tag.SECRET) as Uint8Array).toString('utf8');
        } catch (error) {
          if ((error as BusinessError).code === asset.ErrorCode.NOT_FOUND) return '{}';
          throw new Error('asset');
        }
      }
      case 'writeProfile': {
        const config = new picker.DocumentSaveOptions();
        config.newFileNames = ['HarmonyBackup.abprofile'];
        const paths = await new picker.DocumentViewPicker(this.context).save(config);
        if (paths.length === 0 || !a.text) return false;
        const file = await fs.open(paths[0], fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
        try { return (await fs.write(file.fd, a.text)) === a.text.length; }
        finally { await fs.close(file); }
      }
      case 'readProfile': {
        const options = new picker.DocumentSelectOptions();
        options.maxSelectNumber = 1;
        const paths = await new picker.DocumentViewPicker(this.context).select(options);
        if (!paths.length) return '';
        if ((await fs.stat(paths[0])).size > 1048576) throw new Error('size');
        return fs.readText(paths[0]);
      }
      case 'uuid': return util.generateRandomUUID();
      case 'pick': return this.pick(a);
      case 'hash': return this.hash(a);
      case 'request': return this.request(a, false);
      case 'save': return this.request(a, true);
      case 'open':
        if (!/^https?:\/\//.test(a.url)) throw new Error('scheme');
        this.openPage(a.url, a.userAgent ?? '');
        return true;
      case 'exit': await this.context.terminateSelf(); return true;
      default: throw new Error('action');
    }
  }
}

@Entry
@Component
struct Index {
  private controller: webview.WebviewController = new webview.WebviewController();
  @State private pageUrl: string = '';
  private pageUA: string = '';
  private browser: webview.WebviewController = new webview.WebviewController();
  private bridge: Bridge = new Bridge(this.controller, getContext(this) as common.UIAbilityContext,
    (url: string, ua: string) => {
      this.browser = new webview.WebviewController();
      this.pageUA = ua;
      this.pageUrl = url;
    });

  onBackPress(): boolean {
    if (this.pageUrl.length > 0) {
      if (this.browser.accessBackward()) this.browser.backward();
      else this.pageUrl = '';
      return true;
    }
    this.controller.runJavaScript("if(window.dispatchEvent(new Event('autobackup-back',{cancelable:true}))) window.dispatchEvent(new Event('autobackup-exit'))");
    return true;
  }

  build() {
    Stack() {
      Web({ src: $rawfile('index.html'), controller: this.controller })
        .width('100%').height('100%')
        .javaScriptAccess(true).domStorageAccess(true)
        .visibility(this.pageUrl.length > 0 ? Visibility.Hidden : Visibility.Visible)
        .javaScriptProxy({ object: this.bridge, name: 'AutoBackup', methodList: ['call'], controller: this.controller })
        .onLoadIntercept((event) => {
          if (!event || !event.data.isMainFrame()) return false;
          const url = event.data.getRequestUrl();
          return !/^(resource|file):\/\/[^?#]*\/index\.html$/.test(url);
        })
      // Remote content never gets the local AutoBackup JS proxy.
      if (this.pageUrl.length > 0) {
        Column() {
          Button('关闭浏览器').onClick(() => { this.pageUrl = ''; })
          Web({ src: this.pageUrl, controller: this.browser })
            .width('100%').layoutWeight(1)
            .javaScriptAccess(true).domStorageAccess(true).fileAccess(false)
            .onControllerAttached(() => {
              if (this.pageUA.length > 0) this.browser.setCustomUserAgent(this.pageUA);
            })
            .onLoadIntercept((event) => {
              if (!event || !event.data.isMainFrame()) return false;
              return !/^https?:\/\//i.test(event.data.getRequestUrl());
            })
        }.width('100%').height('100%')
      }
    }
  }
}
