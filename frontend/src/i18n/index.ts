import i18n from 'i18next'
import { initReactI18next } from 'react-i18next'
import de from './de.json'
import en from './en.json'

const KEY = 'midgard.lang'
const stored = localStorage.getItem(KEY)
// The first language of the browser list that the site has (de or en); English otherwise.
const browser =
  (navigator.languages?.length ? navigator.languages : [navigator.language])
    .map((l) => l.toLowerCase().split('-')[0])
    .find((l) => l === 'de' || l === 'en') ?? 'en'

void i18n.use(initReactI18next).init({
  resources: { de: { translation: de }, en: { translation: en } },
  lng: stored === 'de' || stored === 'en' ? stored : browser,
  fallbackLng: 'en',
  interpolation: { escapeValue: false },
})

// Only a choice made on the site is remembered; without one the page keeps following the browser language.
i18n.on('languageChanged', (lng) => {
  document.documentElement.lang = lng
})

export function chooseLanguage(lng: 'de' | 'en') {
  localStorage.setItem(KEY, lng)
  return i18n.changeLanguage(lng)
}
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
