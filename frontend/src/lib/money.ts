import { useTranslation } from 'react-i18next'

/** Formats minor units (cents) of an ISO currency; the decimals come from the currency (JPY has none). */
export function useMoney() {
  const { i18n } = useTranslation()
  return (minor: number, currency: string) => {
    try {
      const f = new Intl.NumberFormat(i18n.language, { style: 'currency', currency: currency.toUpperCase() })
      const digits = f.resolvedOptions().maximumFractionDigits ?? 2
      return f.format(minor / 10 ** digits)
    } catch {
      return `${minor} ${currency}`
    }
  }
}

/** Digits after the decimal point of a currency (2 for EUR, 0 for JPY). */
export function currencyDigits(currency: string) {
  try {
    return new Intl.NumberFormat('en', { style: 'currency', currency: currency.toUpperCase() }).resolvedOptions().maximumFractionDigits ?? 2
  } catch {
    return 2
  }
}
