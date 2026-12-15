import { createRoot } from 'react-dom/client'
import { App, handlers } from './App'
import { connect, type Init } from './bridge'
import './styles.css'

const root = createRoot(document.getElementById('root') as HTMLElement)

function theme(name: 'light' | 'dark', tokensCss?: string) {
  document.documentElement.dataset.theme = name
  if (tokensCss) {
    const style = document.getElementById('tokens') ?? Object.assign(document.createElement('style'), { id: 'tokens' })
    style.textContent = tokensCss
    document.head.prepend(style)
  }
}

function apply(m: Init) {
  document.documentElement.lang = m.lang
  theme(m.theme, m.tokens_css)
}

connect({
  init: (m) => {
    apply(m)
    root.render(<App key={m.lang} init={m} />)
  },
  theme,
  files: (items) => handlers.current?.files(items),
  context: (c) => handlers.current?.context(c),
  event: () => handlers.current?.event(),
  tick: () => handlers.current?.tick(),
})
