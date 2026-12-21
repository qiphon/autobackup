import { it, expect, vi, afterEach } from 'vitest'
import { createCommands } from '../harmony/commands.mjs'
const uuid='00000000-0000-0000-0000-000000000000'
function setup() {
  const store = new Map(), requests=[], replies=[]
  const native = vi.fn(async (action,args)=>{
    if (action==='credentials') {
      if (args.text) store.set('asset',args.text)
      return store.get('asset')||'{}'
    }
    if (action==='uuid') return uuid
    if (action==='hash') return {size:10,hashes:['a','b']}
    if (action==='request') {
      requests.push(args)
      const next=replies.shift()
      if (next===undefined) throw Error('unexpected request')
      return typeof next==='string'?next:JSON.stringify(next)
    }
    return true
  })
  const invoke=createCommands(native,{getItem:k=>store.get(k),setItem:(k,v)=>store.set(k,v)})
  async function login(){
    replies.push({device_code:'code',user_code:'USER'},{access_token:'TOKEN'})
    await invoke('baidu_start_device_auth',{appKey:'APP',secretKey:'SECRET'})
    await invoke('baidu_poll_device_auth')
  }
  return {invoke,store,replies,native,requests,login}
}
afterEach(()=>vi.unstubAllGlobals())
it('polls only a pending code and clears login on reset',async()=>{
  const {invoke,replies,native}=setup()
  replies.push({device_code:'c',user_code:'U'},{error:'authorization_pending'})
  await invoke('baidu_start_device_auth',{appKey:'K',secretKey:'S'})
  await invoke('baidu_open_device_page')
  expect(native).toHaveBeenCalledWith('open',{url:'https://openapi.baidu.com/device'})
  await invoke('baidu_poll_device_auth')
  expect(await invoke('baidu_auth_status')).toMatchObject({status:'pending',user_code:'U'})
  await invoke('baidu_reset_auth',{forget:true})
  expect(await invoke('baidu_auth_status')).toMatchObject({saved_app_key:null,status:'idle'})
  await expect(invoke('drive_list',{directory:'/'})).rejects.toBe('请先登录')
})
it('preserves large IDs and restricts preview and saving to listed files',async()=>{
  const {login,invoke,replies,native}=setup()
  await login()
  replies.push('{"list":[{"fs_id":987654321012345678,"server_filename":"a.mp3","size":25}]}')
  const {items}=await invoke('drive_list',{directory:'/'})
  const id='987654321012345678'
  expect(items[0].id).toBe(id)
  await expect(invoke('drive_preview',{directory:'/other',id})).rejects.toBeTruthy()
  const data={list:[{dlink:'https://d.pcs.baidu.com/file'}]}
  replies.push(data,data,{list:[{dlink:'https://baidu.com.example.org/'}]})
  expect((await invoke('drive_preview',{directory:'/',id})).url).toContain('access_token=TOKEN')
  await invoke('drive_close',{ticket:id})
  await invoke('drive_download',{directory:'/',id})
  expect(native).toHaveBeenCalledWith('save',expect.objectContaining({size:25}))
  await expect(invoke('drive_preview',{directory:'/',id})).rejects.toBeTruthy()
})
it('maps backup names, pagination and cloud config without executing imported links',async()=>{
  const {login,invoke,replies}=setup()
  await login()
  const folder='Backup'
  replies.push({list:Array.from({length:100},(_,i)=>({fs_id:i+1,size:1,server_filename:i?'autobackup-file-'+uuid+'-a.jpg':'autobackup-config-'+uuid+'.json'}))})
  const page=await invoke('list_file_backups',{folder,offset:100})
  expect(page.has_more).toBe(true)
  expect(page.names[1]).toBe('a.jpg')
  const data={list:[{dlink:'https://d.pcs.baidu.com/f'}]}
  replies.push(data,{schema_version:1,lan_display_name:'Phone',homepage:'https://example.org/'},data,{schema_version:2,bookmarks:['javascript:alert(1)']},data)
  expect(await invoke('read_cloud_config',{folder,id:'1'})).toMatchObject({lan_display_name:'Phone',homepage:'https://example.org/'})
  await expect(invoke('read_cloud_config',{folder,id:'1'})).rejects.toBeTruthy()
  expect(await invoke('download_backup_file',{folder,id:'2'})).toBe(true)
})
it('uploads requested blocks only and verifies the hash before finalizing',async()=>{
  const {login,invoke,replies,requests}=setup()
  await login()
  const args={folder:'Backup',index:1,name:'a.mp4'}
  const pre={uploadid:'id',block_list:[1]}
  replies.push(pre,{md5:'wrong'})
  await expect(invoke('upload_backup_file',args)).rejects.toBe('分片校验失败')
  expect(requests.at(-1).part).toBe(1)
  replies.push(pre,{md5:'b'},{errno:0})
  await invoke('upload_backup_file',args)
  expect(requests.at(-1).url).toContain('method=create')
})
it('backs up name and bookmarks without account secrets',async()=>{
  const {invoke,login,native,replies}=setup()
  await login()
  await invoke('restore_cloud_name',{name:'Phone'})
  expect((await invoke('lan_sharing_status')).name).toBe('Phone')
  replies.push({return_type:2})
  await invoke('backup_configuration',{folder:'Backup',bookmarks:[],homepage:'https://example.org/'})
  const data=native.mock.calls.find(([action])=>action==='hash')[1].text
  expect(JSON.parse(data)).toMatchObject({schema_version:2,lan_display_name:'Phone',bookmarks:[],homepage:'https://example.org/'})
  expect(data).not.toMatch(/TOKEN|SECRET/)
})
it.each(['..','a/b','a\\b',''])('rejects unsafe app folder %s',async folder=>{
  await expect(setup().invoke('backup_configuration',{folder})).rejects.toBeTruthy()
})
it('encrypts local history, rejects wrong password and restores with confirmation',async()=>{
  const {invoke,login,store}=setup()
  vi.stubGlobal('confirm',()=>true)
  await login()
  const args={folder:'Backup',password:'abcdefghij',includeLogin:true,scopes:['videos']}
  await invoke('local_profile',{...args,action:'export'})
  const [historyId]=await invoke('profile_history')
  expect(store.get('profiles')).not.toMatch(/SECRET|TOKEN/)
  await invoke('baidu_reset_auth',{forget:true})
  await expect(invoke('local_profile',{action:'history',historyId,password:'abcdefghik'})).rejects.toBeTruthy()
  expect(await invoke('local_profile',{...args,action:'history',historyId})).toMatchObject({done:true,hasLogin:true})
  expect((await invoke('baidu_auth_status')).status).toBe('connected')
})
it('checks invitations and sends URLs only to the isolated browser',async()=>{
  const {invoke,native}=setup()
  const token='a'.repeat(32)
  await invoke('lan_send',{link:'http://192.168.0.5:3333/'+token})
  for (const host of ['10.foo.com','8.8.8.8','localhost','172.32.0.1'])
    await expect(invoke('lan_send',{link:'http://'+host+':3333/'+token})).rejects.toBeTruthy()
  await expect(invoke('open_browser',{address:'file:///etc'})).rejects.toBeTruthy()
  await invoke('open_browser',{address:'https://example.org'})
  expect(native).toHaveBeenCalledTimes(2)
  expect(await invoke('browser_bookmarks')).toBeNull()
})
it('forwards picker and confirmed exit, never reports background success',async()=>{
  const {invoke,native}=setup()
  await invoke('select_backup_sources',{mode:'images'})
  expect(native).toHaveBeenCalledWith('pick',{mode:'images'})
  await expect(invoke('media_backup',{mode:'both'})).rejects.toBeTruthy()
  await invoke('plugin:app|exit')
  expect(native).toHaveBeenCalledWith('exit')
})
it('reloads credentials from native storage and overwrites them on disconnect',async()=>{
  const {login,store,native}=setup()
  await login()
  const restarted=createCommands(native)
  expect((await restarted('baidu_auth_status')).status).toBe('connected')
  await restarted('baidu_reset_auth',{forget:true})
  expect(store.get('asset')).toBe('{}')
})

it('passes an explicit UA only to the browser and rejects header injection', async()=>{
  const {invoke,native}=setup()
  const address='https://example.org/'
  await invoke('open_browser',{address,userAgent:'Desktop/1'})
  expect(native).toHaveBeenCalledWith('open',{url:address,userAgent:'Desktop/1'})
  await expect(invoke('open_browser',{address,userAgent:'x\r\nInjected: y'})).rejects.toBeTruthy()
  expect(await invoke('supports_mac_folder_backup')).toBe(false)
})

it('only deletes the exact listed file and invalidates the selection',async()=>{
  const {login,invoke,replies,requests}=setup()
  await login()
  replies.push({list:[{fs_id:42,server_filename:'a.txt',size:1}]},{errno:0,info:[{errno:0}]})
  await invoke('drive_list',{directory:'/'})
  const item={id:'42',directory:'/',name:'a.txt',folder:false}
  await expect(invoke('drive_delete',{...item,name:'b.txt'})).rejects.toBeTruthy()
  await invoke('drive_delete',item)
  expect(new URLSearchParams(requests.at(-1).body).get('filelist')).toBe('["/a.txt"]')
  await expect(invoke('drive_delete',item)).rejects.toBeTruthy()
})
