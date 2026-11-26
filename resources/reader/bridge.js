// Rust <-> foliate-js bridge. Rust calls window.md.*; we post JSON messages to the "md" handler.
import './foliate-js/view.js'

const post = (type, data = {}) => window.webkit.messageHandlers.md.postMessage(JSON.stringify({ type, ...data }))
// Book documents never run scripts or load remote resources (SPEC §16).
const CSP = `<meta http-equiv="Content-Security-Policy" content="default-src blob: data: md:; script-src 'none'; style-src blob: data: md: 'unsafe-inline'"/>`
// Inkwright tokens: dark = paper-1/ink (Night shift), light = paper-2/ink (Newsprint).
const THEMES = { light: ['#faf9f5', '#0e0e0d'], dark: ['#161615', '#edeae2'], sepia: ['#f4ecd8', '#5b4636'] }

const view = document.createElement('foliate-view')
document.body.append(view)

const css = s => `
  html { color-scheme: ${s.theme === 'dark' ? 'dark' : 'light'}; }
  html, body { background: ${THEMES[s.theme][0]} !important; color: ${THEMES[s.theme][1]} !important; }
  body { font-family: ${s.font} !important; font-size: ${s.fontSize}% !important; }
  p, li, blockquote, dd { line-height: ${s.lineHeight} !important; }
  a:link { color: ${s.theme === 'dark' ? 'lightblue' : 'inherit'}; }
  pre { white-space: pre-wrap !important; }`

const flatten = (items, depth = 0) => (items ?? []).flatMap(i => [{ label: i.label?.trim() ?? '', href: i.href, depth }, ...flatten(i.subitems, depth + 1)])

window.md = {
  async open(url, last, style) {
    try {
      await view.open(url)
      view.book.transformTarget?.addEventListener('data', ({ detail }) => {
        detail.data = Promise.resolve(detail.data)
          .then(d => typeof d === 'string' && /html|xml/.test(detail.type) ? d.replace(/<head[^>]*>/i, m => m + CSP) : d)
          .catch(e => { console.error(e); return '' })
      })
      this.style(style)
      view.addEventListener('relocate', e => post('relocate', { cfi: e.detail.cfi, fraction: e.detail.fraction, label: e.detail.tocItem?.label ?? '' }))
      const t = view.book.metadata?.title
      post('open', { title: typeof t === 'string' ? t : (t ? Object.values(t)[0] : ''), toc: flatten(view.book.toc) })
      await view.init({ lastLocation: last || null, showTextStart: !last })
    } catch (e) {
      post('error', { message: String(e?.message ?? e) })
    }
  },
  style(s) {
    document.body.className = s.theme
    view.renderer?.setStyles?.(css(s))
    view.renderer?.setAttribute('flow', s.flow)
    view.renderer?.setAttribute('max-inline-size', `${s.width}px`)
    view.renderer?.setAttribute('gap', '6%')
  },
  next: () => view.next(),
  prev: () => view.prev(),
  left: () => view.goLeft(),
  right: () => view.goRight(),
  goTo: t => view.goTo(t),
  fraction: f => view.goToFraction(f),
}
post('ready')
