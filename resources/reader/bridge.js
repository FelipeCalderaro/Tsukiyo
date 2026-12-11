// Rust <-> foliate-js bridge. Rust calls window.md.*; we post JSON messages to the "md" handler.
import './foliate-js/view.js'

const post = (type, data = {}) => window.webkit.messageHandlers.md.postMessage(JSON.stringify({ type, ...data }))
// Book documents never run scripts or load remote resources (SPEC §16).
const CSP = `<meta http-equiv="Content-Security-Policy" content="default-src blob: data: md:; script-src 'none'; style-src blob: data: md: 'unsafe-inline'"/>`
// Quiet Atelier reader surfaces: light = Paper, dark = Charcoal, sepia = Lamp; [background, text, link].
const THEMES = { light: ['#EBE8E1', '#2B2925', '#3A5A7A'], dark: ['#1C1B19', '#DAD4C8', '#93AECB'], sepia: ['#E8DEC9', '#3E3427', '#3A5A7A'] }

const view = document.createElement('foliate-view')
document.body.append(view)

// Literata (the design system's reading face) comes from the app over md://, since the web process can't see fonts
// the app registered.
const FACES = `
  @font-face { font-family: "Literata"; font-style: normal; font-weight: 200 900; src: url("md://app/fonts/Literata.ttf"); }
  @font-face { font-family: "Literata"; font-style: italic; font-weight: 200 900; src: url("md://app/fonts/Literata-Italic.ttf"); }`
const family = f => f === 'Literata' ? '"Literata", serif' : f
const css = s => `${FACES}
  html { color-scheme: ${s.theme === 'dark' ? 'dark' : 'light'}; }
  html, body { background: ${THEMES[s.theme][0]} !important; color: ${THEMES[s.theme][1]} !important; }
  body { font-family: ${family(s.font)} !important; font-size: ${s.fontSize}% !important; }
  p, li, blockquote, dd { line-height: ${s.lineHeight} !important; }
  /* A book's own text colours were set for white paper (grey on Paper/Lamp, black on Charcoal): text takes the
     theme's ink, links the theme's link colour; on Charcoal, boxes a book paints white are cleared too. */
  body *:not(a):not(a *) { color: inherit !important; }
  ${s.theme === 'dark' ? 'body * { background-color: transparent !important; }' : ''}
  a:link, a:visited, a * { color: ${THEMES[s.theme][2]} !important; }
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
