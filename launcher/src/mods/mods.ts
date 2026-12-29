// The Mods page: list, order, on/off, install (files, folder, .zip, drag and
// drop) and remove. The Rust side is src-tauri/src/mods.rs.
// Drag and drop, the install report and the problem line are modelled on the
// mod manager of larp-more-better 0.8.1 (gui/mods_view.rs, GPL-3.0-or-later),
// rewritten for this launcher.

import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open } from '@tauri-apps/plugin-dialog'
import strings from './strings.json'

type ProblemCode = 'broken' | 'not64Bit' | 'notDll' | 'unreadable' | 'duplicate' | 'missingDlls'

export interface ModProblem {
  code: ProblemCode
  /** The missing DLLs. */
  names: string[]
}

export interface ModRow {
  name: string
  path: string
  kind: string
  size: number
  enabled: boolean
  position: number | null
  /** The enabled mod that loads this one in Tequila's place. */
  host: string | null
  isHost: boolean
  problem: ModProblem | null
}

interface Package {
  id: string, title: string, version: string, enabled: boolean, manual: boolean, files: Record<string,string>
}
interface Release { id: string, name: string, url: string, version: string, sha256: string }
interface Library {
  hosts: string[], packages: Package[], last: string, rollback: string[], presets: string[], active: string,
  safe: boolean, crashed: boolean, good: boolean, feed: string, key: string, serial: number, releases: Release[],
  missing: Record<string,string[]>, catalog: [string,string,string][], error: string
}
export interface ModList {
  library?: Library
  compatibility?: {
    catalogSize?: number, automatic?: [string, string, string, boolean, boolean][],
    hosts: string[], plugins: string[], scripts: string[], profiles: [string, string, boolean][],
    warnings: string[], runtime: string[], lastRun: string, cacheBytes: number, cacheCount: number
  }
  dir: string
  allOff: boolean
  envOff: boolean
  gameFolder: string | null
  mods: ModRow[]
}

/** With `conflicts`, nothing was installed: the player has to agree first. */
interface InstallReport {
  list: ModList
  installed: string[]
  conflicts: string[]
  notes: string[]
}

/** What main.ts lends to this page. */
export interface ModsHost {
  config(): unknown
  /** The Mods page is the one on screen. */
  active?(): boolean
  changed?(value: string): void
  visible(): boolean
  /** Draws the current page again. */
  redraw(): void
  notice(text?: unknown, error?: boolean): void
  esc(value: unknown): string
  formatBytes(bytes: number): string
  icons: Record<'info' | 'chevronUp' | 'chevron' | 'upload' | 'folder' | 'refresh', string>
}

export interface ModsPage {
  summary(): string
  render(): string
  refresh(): Promise<void>
  /** The page was opened: drop old questions and read the folder. */
  opened(): void
  /** Another tequila.exe was chosen. */
  reset(): void
  /** Each returns false when the event is not one of this page's. */
  action(name: string): Promise<boolean>
  click(button: HTMLElement): Promise<boolean>
  change(input: HTMLInputElement | HTMLSelectElement): boolean
}

const MOD_FILES = ['dll', 'asi', 'zip', 'luau', 'lua']
const SETTINGS_FILES = ['ini', 'json', 'toml', 'cfg', 'txt']
const VC_RUNTIME = /^(msvcp|vcruntime|concrt)140/i

function fill(text: string, ...values: (string | number)[]): string {
  return text.replace(/\{(\d)\}/g, (key, index) => String(values[Number(index)] ?? key))
}

export function createModsPage(host: ModsHost): ModsPage {
  const { esc, icons } = host

  let list: ModList | undefined
  let failed: string | undefined
  let busy = false
  let installing = false
  let dropping = false
  let request = 0
  /** Sources waiting for an answer about the files they would replace. */
  let pending: { sources: string[]; conflicts: string[] } | undefined
  let notes: string[] = []

  function summary() {
    const lib = list?.library
    if (!lib) return "Mod Manager"
    if (lib.crashed) return "Last launch failed · Recovery"
    if (lib.safe) return "Safe mode · Mods off"
    if (list?.allOff || list?.envOff || lib.active === 'Vanilla') return "Mods off"
    return (lib.active || 'Current setup') + ' · ' + lib.packages.filter(p=>p.enabled).length + ' enabled'
  }
  const redraw = () => {
    host.changed?.(summary())
    if (host.visible()) host.redraw()
  }
  const locked = () => busy || host.active?.() || !list || !!list.gameFolder

  function problemText({ code, names }: ModProblem): string {
    if (code !== 'missingDlls') return strings[code]
    if (names.some(name => /^vise_core\.dll$/i.test(name))) return strings.needsVise
    if (names.every(name => VC_RUNTIME.test(name))) return strings.needsVcRuntime
    return fill(strings.missingDlls, names.join(', '))
  }

  function renderRow(mod: ModRow, enabled: number): string {
    const name = esc(mod.name)
    const lock = locked()
    const position = mod.position ?? 0
    let detail = strings.disabled
    if (mod.enabled) {
      if (mod.host) detail = fill(strings.loadedBy, mod.host)
      else detail = fill(mod.isHost ? strings.loadsAsi : strings.loads, position, enabled)
    }
    const move = (to: number, icon: string, title: string, label: string, end: boolean) => `
        <button type="button" class="btn sm icon-only ghost" data-mod-move="${name}" data-mod-position="${to}"
          title="${title}" aria-label="${esc(fill(label, mod.name))}" ${lock || end ? 'disabled' : ''}>${icon}</button>`
    // The host decides the order of the mods it loads.
    const managed=list?.library?.packages.some(p=>!p.manual && Object.keys(p.files).some(f=>f.toLowerCase()==='mods/'+mod.name.toLowerCase()))
    const order = mod.enabled && !mod.host
      ? move(position - 1, icons.chevronUp, strings.loadEarlier, strings.loadNameEarlier, position <= 1)
        + move(position + 1, icons.chevron, strings.loadLater, strings.loadNameLater, position >= enabled)
      : ''
    const dot = !mod.enabled ? 'hollow' : mod.problem ? 'warn' : 'ok'

    return `
    <article class="runtime-row">
      <div class="runtime-info">
        <div class="runtime-title-line">
          <span class="dot ${dot}"></span>
          <h2 class="runtime-title" title="${esc(mod.path)}" data-no-i18n>${name}</h2>
          <span class="runtime-folder-tag">${esc(mod.kind.toUpperCase())}</span>
        </div>
        <p class="runtime-detail"><span>${esc(detail)}</span> · <span>${host.formatBytes(mod.size)}</span></p>
        ${mod.problem ? `<p class="mods-problem">${esc(problemText(mod.problem))}</p>` : ''}
      </div>
      <div class="runtime-actions">
        ${order}
        ${managed ? '<span class="v-state">Library</span>' : `<button type="button" class="btn sm ghost" data-mod-remove="${name}" aria-label="${esc(fill(strings.removeName, mod.name))}" ${lock ? 'disabled' : ''}>${strings.remove}</button>
        <label class="switch">
          <input type="checkbox" data-mod-toggle="${name}" aria-label="${esc(fill(strings.enableName, mod.name))}" ${mod.enabled ? 'checked' : ''} ${lock ? 'disabled' : ''}>
          <span class="switch-track"></span>
        </label>`}
      </div>
    </article>`
  }

  /** `title` and `body` are HTML. */
  function renderCallout(title: string, body: string, actions = ''): string {
    return `
    <div class="callout" role="note">
      <div class="callout-body">
        <span class="callout-icon">${icons.info}</span>
        <div class="callout-text"><strong>${title}</strong> ${body}</div>
      </div>
      ${actions ? `<div class="callout-actions">${actions}</div>` : ''}
    </div>`
  }

  function renderCallouts(): string {
    let html = list?.library ? '<div class="v-trust">Install trusted mods only. Native plugins run with the game and can access your PC.</div>' : renderCallout(strings.trustTitle, `<span>${strings.trustText}</span>`)
    if (list?.envOff) html += renderCallout(strings.envOffTitle, `<span>${strings.envOffText}</span>`)
    if (list?.gameFolder) html += renderCallout(strings.readOnlyTitle, `<span>${strings.readOnlyText}</span>`)
    if (pending) {
      const text = pending.conflicts.length === 1 ? strings.conflictOne : strings.conflictMany
      html += renderCallout(
        esc(fill(text, pending.conflicts.join(', '))),
        `<span>${strings.conflictText}</span>`,
        `<button type="button" class="btn sm primary" data-action="mods-replace" ${locked() ? 'disabled' : ''}>${strings.replace}</button>
         <button type="button" class="btn sm ghost" data-action="mods-replace-cancel">${strings.cancel}</button>`,
      )
    }
    if (notes.length) {
      html += renderCallout(
        strings.notesTitle,
        `<ul class="mods-notes">${notes.map(note => `<li>${esc(note)}</li>`).join('')}</ul>`,
        `<button type="button" class="btn sm ghost" data-action="mods-notes-dismiss">${strings.dismiss}</button>`,
      )
    }
    return html
  }

  function compatibility(lock: string): string {
    const data = list?.compatibility
    if (!data) return ''
    const chip = (value: string) => `<span data-no-i18n>${esc(value)}</span>`
    const names = (group: string[]) => group.length
      ? `<div class="modkit-tags">${group.map(chip).join('')}</div>` : ''
    const auto = data.automatic ?? []
    const ready = auto.filter(p => p[4]).length
    const inventory = [...data.plugins, ...data.scripts]
    const issues = data.warnings.length
    const summary = issues ? `${issues} to review` : 'No conflicts detected'
    return `<section class="card modkit" aria-label="Native compatibility">
      <div class="modkit-line">
        <strong class="card-title">Native compatibility</strong>
        <span class="readiness-pill"><span class="dot ${issues ? 'warn' : 'ok'}"></span>${summary}</span>
      </div>
      <div class="modkit-stats">
        <div><strong>${data.plugins.length}</strong><span>Plugins</span></div>
        <div><strong>${data.scripts.length}</strong><span>Scripts</span></div>
        <div><strong>${ready + data.profiles.filter(p => p[2]).length}</strong><span>Profiles selected</span></div>
        <div><strong>${esc(host.formatBytes(data.cacheBytes))}</strong><span>Mod shader cache</span></div>
      </div>
      ${names(data.hosts)}
      ${data.warnings.map(w => `<p class="mods-problem">${esc(w)}</p>`).join('')}
      ${data.catalogSize ? `<details class="modkit-fold"><summary>Automatic profiles <span>${auto.length} detected · ${ready} ready · ${data.catalogSize} in catalog</span></summary>
        <p>Tequila checks installed files on each Native start. Settings apply when the required modules load. Script profiles check the Luau host only.</p>
        ${auto.map(([id, name, caps, enabled]) => `<div class="modkit-line modkit-auto"><div><strong data-no-i18n>${esc(name)}</strong><span class="modkit-hint" data-no-i18n>${esc(caps)}</span></div>
          <label class="switch"><input type="checkbox" data-mod-profile="auto:${esc(id)}" aria-label="Enable automatic profile ${esc(name)}" ${enabled ? 'checked' : ''} ${lock}><span class="switch-track"></span></label></div>`).join('')}
      </details>` : ''}
      ${data.profiles.map(([id, capabilities, enabled]) => `<div class="modkit-line"><div><strong data-no-i18n>${esc(id)}</strong><span class="modkit-hint">${esc(capabilities)}</span></div>
        <label class="switch"><input type="checkbox" data-mod-profile="${esc(id)}" aria-label="Enable profile ${esc(id)}" ${enabled ? 'checked' : ''} ${lock}><span class="switch-track"></span></label></div>`).join('')}
      ${data.runtime.length ? `<details class="modkit-fold" open><summary>Last Native launch <span data-no-i18n>${esc(data.lastRun)} UTC</span></summary>${names(data.runtime)}</details>` : ''}
      ${inventory.length ? `<details class="modkit-fold"><summary>Plugin and script files</summary>${names(inventory)}</details>` : ''}
      <details class="modkit-fold"><summary>How to use profiles</summary>
        <p>Known mods are detected automatically. For custom settings, add a manual override under <code>compat/&lt;name&gt;/profile.ini</code>. Use Refresh to rescan. Profiles apply on the next Native start. Turning off a profile leaves the mod and built-in engine support in place.</p>
        <p>Put compatible native shader containers in the profile’s <code>shaders</code> folder. Tequila converts changed packages at launch. Only the mod shader cache is counted above.</p>
      </details>
    </section>`
  }

  const sections = ['Installed', 'Browse', 'Updates', 'Collections', 'Diagnostics', 'Load order']
  let section = 'Installed'
  let query = ''
  let confirm: { op: string, id: string } | undefined
  let working = ''
  const selected = (id: string) => list?.library?.packages.find(p => p.id === id)
  function libraryView(lib: Library, lock: string, rows: string) {
    const { packages, releases, missing } = lib
    const action = (op: string, id: string, label: string, primary = false, disabled = false) =>
      `<button type="button" class="btn sm ${primary ? 'primary' : 'ghost'}" data-work="${op}" data-id="${esc(id)}" ${lock || (disabled ? 'disabled' : '')}>${esc(label)}</button>`
    const enabled = packages.filter(p => p.enabled).length
    const issues = (list?.compatibility?.warnings.length ?? 0) + packages.filter(p=>p.enabled && missing[p.id]?.length).length
    const off = lib.safe || lib.active === 'Vanilla' || list?.allOff || list?.envOff
    const profile = lib.safe ? 'Safe mode' : list?.allOff || list?.envOff ? 'Mods off' : lib.active || 'Current setup'
    const missingDeps = [...new Set(packages.filter(p=>p.enabled).flatMap(p=>missing[p.id]||[]))]
    const needs = (dep: string) => dep.startsWith('vise') ? 'vise' : dep === 'vicehook.dll' ? 'vicehook' : dep === 'phone-kit.asi' ? 'phone-kit' : ''
    const available = releases.filter(r=>!selected(r.id) || selected(r.id)?.version !== r.version)
    const changes = available.filter(r=>selected(r.id))
    const page = (s:string) => `<button type="button" data-work="page" data-id="${s}" aria-pressed="${section===s}">${s}${s==='Installed'? ` <span>${packages.length}</span>` : s==='Diagnostics' && issues ? ` <span>${issues}</span>` : ''}</button>`
    const bar = `<div class="v-toolbar">
        <div class="v-count"><strong>${esc(profile)}</strong><span>${off?'No mods on next launch':`${enabled} of ${packages.length} enabled`}</span></div>
        <div class="v-tools">
          <button type="button" class="btn sm" data-action="mods-refresh" title="Rescan installed files" aria-label="Refresh" ${busy?'disabled':''}>${icons.refresh}</button>
          <button type="button" class="btn sm" data-action="mods-add-folder" ${lock}>${icons.folder} Add folder</button>
          <button type="button" class="btn sm primary" data-action="mods-add" ${lock}>${icons.upload} Install mod</button>
        </div></div>
        <nav class="v-nav" aria-label="Mod Manager sections">${sections.map(page).join('')}</nav>`
    const note=(s:string,b='')=>`<div class="v-note"><span>${esc(s)}</span>${b}</div>`
    const line=(title:string,meta:string,tools:string,status='',tag='')=>`<div class="v-line" data-match="${esc((title+' '+meta).toLowerCase())}">
      <div class="v-name"><strong data-no-i18n>${esc(title)}</strong><span data-no-i18n>${esc(meta)}</span></div>
      <span class="v-state ${tag}">${esc(status)}</span><div class="v-controls">${tools}</div></div>`
    const search=`<label class="v-search"><input type="search" id="v-filter" placeholder="Find a mod or file" aria-label="Search mods" value="${esc(query)}"></label>`
    let head = lib.error ? note(lib.error,action('recover','','Recover')) : ''
    if (host.active?.()) head+=note('Close the game before changing files.')
    if (busy) head+=note(working || (installing ? 'Checking and installing files…' : 'Applying changes…'))
    if (lib.crashed) head+=note('Last launch exited with an error. Review the log or try Safe mode.',action('page','Diagnostics','Review'))
    if (off) head+=note('Mod loading is off. Your selection is saved.',lib.safe?action('safe','','Leave safe mode'):lib.active==='Vanilla'?action('preset','Custom','Use Custom'):list?.allOff?'<button class="btn sm" data-action="mods-all-on">Enable mods</button>':'')
    if (confirm) {
      const r=releases.find(x=>x.id===confirm?.id)
      const msg=confirm.op==='install' && r ? `Install ${r.name} ${r.version} from ${new URL(r.url).hostname}? The archive is checked against SHA-256. Plugins run with the game.${r.id==='phone-kit'?' Includes the Phone Kit host executable.':''}` : `Remove ${selected(confirm.id)?.title}? The library keeps a copy for rollback.`
      head+=note(msg,action('cancel','','Cancel')+action('confirm','',confirm.op==='install'?'Install':'Remove',true))
    }
    let body=''
    if (section==='Installed') {
      body=`<div class="v-sub">${search}<span>Drop ZIP, ASI, DLL or Luau files here</span><button class="btn sm ghost" data-action="mods-folder">${icons.folder} Open folder</button></div>`
      if (missingDeps.length) body+=note('Missing dependencies · '+missingDeps.join(', '),action('page','Browse','Find dependencies'))
      // VISE stays off by default; turning it on here downloads and installs the pinned runner automatically.
      const vise=releases.find(r=>r.id==='vise')
      const ownVise=vise && !selected('vise') && !lib.hosts.includes('vise')
      if (vise && ownVise) body+=line(vise.name,`${vise.version} · Downloaded when you turn it on · Runs VISE mods and Luau scripts. While it is on, some of Tequila’s CPU optimizations are off.`,
        `<label class="switch"><input type="checkbox" data-vise aria-label="Enable ${esc(vise.name)}" ${lock}><span class="switch-track"></span></label>`,'Off','idle')
      body+=packages.map(p=>{
        const missingFiles=missing[p.id]||[]
        const files=[...new Set(Object.keys(p.files).map(f=>f.split('/').pop()))].join(', ')
        const detail=[p.manual?'Manual':p.version,files].filter(Boolean).join(' · ')
        const toggle=`<label class="switch"><input type="checkbox" data-vtoggle="${esc(p.id)}" aria-label="Enable ${esc(p.title)}" ${p.enabled?'checked':''} ${lock}><span class="switch-track"></span></label>`
        const state=!p.enabled?'Disabled':off?'Paused':missingFiles.length?'Missing files':'Enabled'
        const tools=(p.manual?action('adopt',p.id,'Import'):action('remove',p.id,'Remove'))+toggle
        return line(p.title,missingFiles.length?'Needs '+missingFiles.join(', '):detail,tools,state,!p.enabled||off?'idle':missingFiles.length?'warn':'on')
      }).join('') || ownVise && ' ' || '<div class="v-empty">Drop a ZIP here or choose Install mod to start your library.</div>'
    } else if(section==='Browse' || section==='Updates') {
      const browse=section==='Browse'
      body=`<div class="v-sub">${search}<button class="btn sm" data-tab="Marketplace">Marketplace</button></div>`
      if (browse && missingDeps.length) body+=note('Required by enabled mods · '+missingDeps.join(', '))
      body+=`<h3>${browse?'Available downloads':'Available versions'}</h3>`
      body+=(browse?releases:changes).map(r=>{
        const p=selected(r.id)
        const external = !p && lib.hosts.includes(r.id)
        const same=external || p?.version===r.version
        const needed=missingDeps.some(d=>needs(d)===r.id)
        const url=new URL(r.url)
        return line(r.name,r.version+' · '+url.hostname+' · SHA-256',same?'':action('install',r.id,p?'Review version':'Install',needed),external?'On disk':same?'Installed':needed?'Required':'','on')
      }).join('')||note('No alternative versions listed in the connected catalog.')
      if(browse){
        body+=`<h3>Compatibility profiles · ${lib.catalog.length}</h3>`+lib.catalog.map(([id,n,f])=>line(n,f,'',selected(id)?'Detected':'Profile only',selected(id)?'on':'idle')).join('')
      } else {
        body+='<h3>Version history</h3>'+ (lib.rollback.map(id=>line(selected(id)?.title||id,'Previous package',action('rollback',id,selected(id)?'Roll back':'Restore'))).join('')||note('Previous versions will appear after an update or removal.'))
        body+=`<h3>Signed compatibility catalog</h3><p>Use an HTTPS address and an Ed25519 public key from a publisher you trust. The first successful update pins the key. Current revision ${lib.serial}.</p>
         <div class="v-form"><input id="v-url" aria-label="Catalog URL" placeholder="https://…" value="${esc(lib.feed)}"><input id="v-key" aria-label="Public key" placeholder="Public key · 64 hex digits" value="${esc(lib.key)}" ${lib.key?'readonly':''}>${action('feed','','Check for updates')}</div>`
      }
    } else if(section==='Collections'){
      body='<h3>Launch collections</h3><p>Switches apply immediately to files managed here. Vanilla and Safe mode suppress loading on launch. Save your selection to customize a preset.</p>'
      const desc:Record<string,string>={Story:'All except FasterMP',Multiplayer:'FasterMP and recognized input mods only',Vanilla:'Launch without mods',Custom:'Your selection before switching presets'}
      body+=[...new Set([...Object.keys(desc),...lib.presets])].map(s=>line(s,lib.presets.includes(s)?'Saved selection':desc[s]||'',action('preset',s,lib.active===s?'Selected':'Apply',false,lib.active===s),lib.active===s?'Current':'','on')).join('')
      body+=`<h3>Save current selection</h3><div class="v-form"><input id="v-name" aria-label="Collection name" placeholder="Collection name" maxlength="60">${action('save','','Save collection',true)}</div>`
    } else if(section==='Diagnostics'){
      body='<h3>Recovery</h3>'+line('Safe mode','Launch without loading mods until you turn this off.',action('safe','',lib.safe?'Turn off':'Turn on'),lib.safe?'On':'Off')
       +line('Last install',selected(lib.last)?.title||'No recent installation',action('last','','Disable last mod',false,!selected(lib.last)?.enabled))
       +line('Last clean exit','Restore the managed selection from a successful session.',action('good','','Restore',false,!lib.good))
       +line('Diagnostic report','Save locally in ModLibrary/diagnostics.json',action('report','','Export JSON'))
       +compatibility(lock)
    } else {
      body=note('Order controls apply to native modules in mods/. VISE and ViceHook manage their own plugins.',`<button class="btn sm" data-action="${list?.allOff?'mods-all-on':'mods-all-off'}" ${lock}>${list?.allOff?'Enable mods':'Turn all off'}</button>`)+`<div class="card">${rows}</div>`
    }
    return `<div class="mods-page v-library" aria-busy="${busy}">${bar}${head}${renderCallouts()}<div class="v-list">${body}<div class="v-empty" id="v-miss" hidden>No matches. Try another name.</div></div>
      ${dropping?'<div class="mods-drop">Drop to install</div>':''}</div>`
  }
  async function manage(op:string,id='',value='') {
    confirm=undefined
    notes=[]
    working=op==='install'?'Downloading and checking the release…':op==='adopt'?'Recording original files…':'Applying changes…'
    const work=run<InstallReport>('manage_library',{op,id,value,sources:[],overwrite:false},r=>r.list)
    redraw()
    const result=await work
    working=''
    if(result){
      notes=result.notes
      if(op==='install'||op==='rollback') section='Installed'
      else if(op==='remove') notes=['Removed. Restore from Updates → Version history.']
      redraw()
    }
  }
  async function workspace(button:HTMLElement) {
    const {work:op,id=''}=button.dataset
    const input=(key:string)=>(document.getElementById(key) as HTMLInputElement)?.value.trim()||''
    if(!op)return false
    if(op==='page'){section=id;query='';confirm=undefined;redraw();document.getElementById('canvas')?.scrollTo(0,0);return true}
    if(op==='cancel'){confirm=undefined;redraw();return true}
    if(op==='install'||op==='remove'){confirm={op,id};redraw();document.querySelector<HTMLElement>('[data-work="cancel"]')?.focus();return true}
    if(op==='confirm' && confirm)await manage(confirm.op,confirm.id)
    else if(op==='save')await manage(op,input('v-name'))
    else if(op==='feed')await manage(op,input('v-url'),input('v-key'))
    else await manage(op,id)
    return true
  }
  function filterLibrary(){
    const items=document.querySelectorAll<HTMLElement>('.v-library [data-match]')
    let count=0
    items.forEach(item=>{item.hidden=!(item.dataset.match||'').includes(query.toLowerCase().trim());if(!item.hidden)count++})
    const miss=document.getElementById('v-miss')
    if(miss)miss.hidden=!items.length||!!count
  }
  function render(): string {
    const lock = locked() ? 'disabled' : ''
    const enabled = list ? list.mods.filter(mod => mod.enabled).length : 0
    const off = !!list && (list.allOff || list.envOff)

    let summary = failed ? strings.unavailable : strings.reading
    if (list) {
      if (installing) summary = strings.installing
      else if (off) summary = strings.allOff
      else if (!list.mods.length) summary = strings.none
      else summary = fill(strings.count, enabled, list.mods.length)
    }

    let rows = `<div class="empty-state">${esc(failed ?? strings.reading)}</div>`
    if (list?.mods.length) {
      rows = list.mods.map(mod => renderRow(mod, enabled)).join('')
    } else if (list) {
      rows = list.gameFolder
        ? `<div class="empty-state">${strings.emptyReadOnly}</div>`
        : `<div class="empty-state mods-empty">
            <span class="mods-empty-icon">${icons.upload}</span>
            <strong>${strings.emptyTitle}</strong>
            <span>${strings.emptyText}</span>
          </div>`
    }

    if(list?.library){
      queueMicrotask(filterLibrary)
      return libraryView(list.library,lock,rows)
    }
    return `
    <div class="runtimes-stack mods-page${dropping ? ' mods-dropping' : ''}">
      <section class="runtimes-header-bar">
        <div class="runtimes-summary">
          <div class="runtimes-summary-top">
            <span class="card-title">${strings.title}</span>
            <span class="readiness-pill"><span class="dot ${list && !off ? 'ok' : 'warn'}"></span><span>${summary}</span></span>
          </div>
          ${list ? `<div class="runtimes-dir"><span class="runtimes-dir-text" title="${esc(list.dir)}" data-no-i18n>${esc(list.dir)}</span></div>` : ''}
        </div>
        <div class="runtimes-top-actions">
          <button type="button" class="btn sm primary" data-action="mods-add" ${lock}>${icons.upload}<span>${strings.addFiles}</span></button>
          <button type="button" class="btn sm" data-action="mods-add-folder" ${lock}>${icons.folder}<span>${strings.addFolder}</span></button>
          <button type="button" class="btn sm" data-action="mods-folder" ${list ? '' : 'disabled'}>${icons.folder}<span>${strings.openFolder}</span></button>
          <button type="button" class="btn sm" data-action="mods-refresh">${icons.refresh}<span>${strings.refresh}</span></button>
          <button type="button" class="btn sm" data-action="${list?.allOff ? 'mods-all-on' : 'mods-all-off'}" ${lock}>${list?.allOff ? strings.turnBackOn : strings.turnAllOff}</button>
        </div>
      </section>
      ${renderCallouts()}
      ${compatibility(lock)}
      <section class="card" aria-label="${strings.listLabel}">${rows}</section>
      ${dropping ? `<div class="mods-drop" aria-hidden="true"><span>${strings.dropTitle}</span></div>` : ''}
    </div>`
  }

  async function refresh(): Promise<void> {
    const mine = ++request
    try {
      const next = await invoke<ModList>('list_mods', { config: host.config() })
      if (mine !== request) return
      list = next
      failed = undefined
    } catch (error) {
      if (mine !== request) return
      list = undefined
      failed = String(error)
    }
    redraw()
  }

  /** Runs one command that changes the folder. Undefined after a failure. */
  async function run<T>(command: string, args: Record<string, unknown>, listOf: (result: T) => ModList): Promise<T | undefined> {
    if (busy) {
      host.notice(strings.busy, true)
      return undefined
    }
    busy = true
    const mine = ++request
    let result: T | undefined
    try {
      result = await invoke<T>(command, { config: host.config(), ...args })
      if (mine === request) {
        list = listOf(result)
        failed = undefined
      }
    } catch (error) {
      host.notice(error, true)
    }
    busy = false
    installing = false
    // Read the folder again after a failure, or when a refresh started meanwhile
    // may have seen it half changed.
    if (result === undefined || mine !== request) await refresh()
    redraw()
    return result
  }

  const change = (command: string, args: Record<string, unknown>) =>
    run<ModList>(command, args, next => next)

  async function install(sources: string[], overwrite = false): Promise<void> {
    if (!sources.length) return
    if (locked()) {
      host.notice(busy ? strings.busy : strings.cannotDrop, true)
      return
    }
    pending = undefined
    notes = []
    installing = true
    const work = run<InstallReport>('manage_library', { op:'add', id:'', value:'', sources, overwrite }, report => report.list)
    redraw()
    const report = await work
    if (!report) return
    section="Installed"; query=""; confirm=undefined
    notes = report.notes
    if (report.conflicts.length) pending = { sources, conflicts: report.conflicts }
    else if (report.installed.length) host.notice(fill(strings.added, report.installed.join(', ')))
    else host.notice(strings.nothingAdded)
    redraw()
  }

  async function pick(directory: boolean): Promise<void> {
    const chosen = await open(directory
      ? { title: strings.pickFolder, directory: true, multiple: false }
      : {
          title: strings.pickFiles,
          directory: false,
          multiple: true,
          filters: [
            { name: strings.filterMods, extensions: MOD_FILES },
            { name: strings.filterAll, extensions: [...MOD_FILES, ...SETTINGS_FILES] },
          ],
        })
    if (chosen) await install(Array.isArray(chosen) ? chosen : [chosen])
  }

  function setDropping(next: boolean): void {
    if (dropping === next) return
    dropping = next
    redraw()
  }

  // The window reports files dragged over it with their full paths. Other
  // pages ignore them.
  void getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type === 'enter') {
      setDropping(host.visible() && payload.paths.length > 0 && !locked())
    } else if (payload.type === 'leave') {
      setDropping(false)
    } else if (payload.type === 'drop') {
      setDropping(false)
      if (host.visible()) void install(payload.paths)
    }
  }).catch(error => console.warn('Drag and drop is not available', error))

  document.addEventListener('input',e=>{
    if(e.target instanceof HTMLInputElement && e.target.id==='v-filter'){query=e.target.value;filterLibrary()}
  })
  return {
    summary,
    render,
    refresh,
    opened() {
      if (list?.library?.crashed) section='Diagnostics'
      confirm=undefined
      pending = undefined
      notes = []
      dropping = false
      void refresh()
    },
    reset() {
      confirm=undefined; section="Installed"; query=""
      list = undefined
      failed = undefined
      pending = undefined
      notes = []
      request++
      if (host.visible()) void refresh()
    },
    async action(name) {
      switch (name) {
        case 'mods-add':
          await pick(false)
          return true
        case 'mods-add-folder':
          await pick(true)
          return true
        case 'mods-replace':
          if (pending) await install(pending.sources, true)
          return true
        case 'mods-replace-cancel':
          pending = undefined
          redraw()
          return true
        case 'mods-notes-dismiss':
          notes = []
          redraw()
          return true
        case 'mods-folder':
          await invoke('open_mods_folder', { config: host.config() })
          return true
        case 'mods-refresh':
          await refresh()
          return true
        case 'mods-all-off':
        case 'mods-all-on':
          await change('set_mods_off', { off: name === 'mods-all-off' })
          return true
        default:
          return false
      }
    },
    async click(button) {
      if(button.dataset.work) return workspace(button)
      const { modMove, modPosition, modRemove } = button.dataset
      if (modMove) {
        await change('move_mod', { name: modMove, position: Number(modPosition) })
        return true
      }
      if (modRemove) {
        if (await change('remove_mod', { name: modRemove })) host.notice(fill(strings.removed, modRemove))
        return true
      }
      return false
    },
    change(input) {
      if(input.dataset.vise!==undefined){
        confirm={op:'install',id:'vise'};redraw()
        return true
      }
      if(input.dataset.vtoggle){void manage('toggle',input.dataset.vtoggle);return true}
      if (input.dataset.modProfile) {
        void change('set_mod_profile', { id: input.dataset.modProfile, enabled: (input as HTMLInputElement).checked })
        return true
      }
      const name = input.dataset.modToggle
      if (!name) return false
      void change('set_mod_enabled', { name, enabled: (input as HTMLInputElement).checked })
      return true
    },
  }
}
