import { createRoot } from 'react-dom/client'
import { App, handlers } from './App'
import { connect, type Init } from './bridge'
import './styles.css'

const root = createRoot(document.getElementById('root') as HTMLElement)

function apply(m: Init) {
  const html = document.documentElement
  html.lang = m.lang
  html.dataset.theme = m.theme
  if (m.tokens_css) {
    const style = document.getElementById('tokens') ?? Object.assign(document.createElement('style'), { id: 'tokens' })
    style.textContent = m.tokens_css
    document.head.prepend(style)
  }
}

connect({
  init: (m) => {
    apply(m)
    root.render(<App key={`${m.lang}-${m.theme}`} init={m} />)
  },
  context: (c) => handlers.current?.context(c),
  event: () => handlers.current?.event(),
  tick: () => handlers.current?.tick(),
})
