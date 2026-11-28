import i18n from 'i18next'
import { initReactI18next } from 'react-i18next'
import de from './de.json'
import en from './en.json'

const KEY = 'midgard.lang'
const stored = localStorage.getItem(KEY)
const browser = navigator.language.toLowerCase().startsWith('de') ? 'de' : 'en'

void i18n.use(initReactI18next).init({
  resources: { de: { translation: de }, en: { translation: en } },
  lng: stored === 'de' || stored === 'en' ? stored : browser,
  fallbackLng: 'en',
  interpolation: { escapeValue: false },
})

i18n.on('languageChanged', (lng) => {
  localStorage.setItem(KEY, lng)
  document.documentElement.lang = lng
})
document.documentElement.lang = i18n.language

export function errorText(t: (k: string) => string, e: unknown): string {
  const code = (e as { code?: string })?.code
  if (code) {
    const key = `errors.${code}`
    const text = t(key)
    if (text !== key) return text
  }
  return t('common.error')
}

export default i18n
