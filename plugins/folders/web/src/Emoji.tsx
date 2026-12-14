// Emoji are stored as Unicode and drawn as Noto Emoji SVG, so every OS shows the same picture (Linux may have no color font).
import { EmojiPicker } from 'frimousse'
import * as React from 'react'
import type { T } from './i18n'
import { emojiFile } from './model'

const EMOJIBASE: Record<string, string> = { en: 'en', ja: 'ja', 'zh-Hans': 'zh', ko: 'ko', es: 'es', fr: 'fr', 'pt-BR': 'pt' }
/** Noto Emoji in @iconify-json/noto covers Emoji 15.1; frimousse would otherwise probe the OS font. */
const EMOJI_VERSION = 15.1

export function Emoji({ char, size = 20, label }: { char: string; size?: number; label?: string }) {
  const [failed, setFailed] = React.useState(false)
  React.useEffect(() => setFailed(false), [char])
  if (failed)
    return (
      <span className="emoji-text" style={{ fontSize: size * 0.85, width: size, height: size }} role="img" aria-label={label ?? char}>
        {char}
      </span>
    )
  return (
    <img
      className="emoji"
      src={`./emoji/${emojiFile(char)}.svg`}
      width={size}
      height={size}
      alt={label ?? char}
      draggable={false}
      onError={() => setFailed(true)}
    />
  )
}

export function Picker({ lang, t, onPick, onReset }: { lang: string; t: T; onPick: (e: string) => void; onReset?: () => void }) {
  const base = new URL('./emojibase', location.href).href
  return (
    <div className="picker" role="dialog" aria-label={t('emoji.title')}>
      <EmojiPicker.Root
        className="picker-root"
        locale={EMOJIBASE[lang] ?? 'en'}
        emojibaseUrl={base}
        emojiVersion={EMOJI_VERSION}
        columns={8}
        onEmojiSelect={(e) => onPick(e.emoji)}
      >
        <EmojiPicker.Search className="input" placeholder={t('emoji.search')} autoFocus />
        <EmojiPicker.Viewport className="picker-viewport">
          <EmojiPicker.Loading className="picker-note">{t('emoji.loading')}</EmojiPicker.Loading>
          <EmojiPicker.Empty className="picker-note">{t('emoji.none')}</EmojiPicker.Empty>
          <EmojiPicker.List
            className="picker-list"
            components={{
              CategoryHeader: ({ category, ...p }) => (
                <div {...p} className="picker-category">
                  {category.label}
                </div>
              ),
              Row: ({ children, ...p }) => (
                <div {...p} className="picker-row">
                  {children}
                </div>
              ),
              Emoji: ({ emoji, ...p }) => (
                <button {...p} className="picker-emoji" data-active={emoji.isActive ? '' : undefined}>
                  <Emoji char={emoji.emoji} size={24} label={emoji.label} />
                </button>
              ),
            }}
          />
        </EmojiPicker.Viewport>
      </EmojiPicker.Root>
      <div className="picker-foot">
        {onReset ? (
          <button type="button" className="button ghost" onClick={onReset}>
            {t('emoji.reset')}
          </button>
        ) : (
          <span />
        )}
        <span className="credits">{t('credits')}</span>
      </div>
    </div>
  )
}
