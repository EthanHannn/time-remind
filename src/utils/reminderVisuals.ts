import type { Language } from '../i18n/messages'
import type { MascotStyle } from './mascotStyles'
import appIconMain from '../assets/icons/app/app-icon-main.png'
import customBell from '../assets/icons/reminder/custom-bell.png'
import customChecklist from '../assets/icons/reminder/custom-checklist.png'
import customLeaf from '../assets/icons/reminder/custom-leaf.png'
import customStar from '../assets/icons/reminder/custom-star.png'
import reminderDrink from '../assets/icons/reminder/reminder-drink.png'
import reminderEyeCare from '../assets/icons/reminder/reminder-eye-care.png'
import reminderRest from '../assets/icons/reminder/reminder-rest.png'
import reminderStand from '../assets/icons/reminder/reminder-stand.png'
import { messages } from '../i18n/messages'
import { getMascotAsset } from './mascotStyles'

export type ReminderTypeKey = 'drink' | 'rest' | 'eye_care' | 'stand' | 'custom'
export type CustomReminderIconKey = 'custom_star' | 'custom_bell' | 'custom_checklist' | 'custom_leaf'

export const customReminderIconOptions: Array<{
  key: CustomReminderIconKey
  asset: string
  labelKey: string
}> = [
  { key: 'custom_star', asset: customStar, labelKey: 'form.customIconStar' },
  { key: 'custom_bell', asset: customBell, labelKey: 'form.customIconBell' },
  { key: 'custom_checklist', asset: customChecklist, labelKey: 'form.customIconChecklist' },
  { key: 'custom_leaf', asset: customLeaf, labelKey: 'form.customIconLeaf' },
]

const customReminderIconMap = Object.fromEntries(
  customReminderIconOptions.map(option => [option.key, option.asset]),
) as Record<CustomReminderIconKey, string>

export interface ReminderVisual {
  type: ReminderTypeKey
  label: string
  description: string
  shortMessage: string
  defaultName: string
  defaultIntervalMinutes: number
  defaultBreakDurationMinutes?: number
  defaultBreakNotificationEnabled?: boolean
  defaultActionDurationSeconds?: number
  accent: string
  accentSoft: string
  borderSoft: string
  badgeBackground: string
  iconAsset?: string
  mascotAsset?: string
  statusAsset?: string
  iconText?: string
}

const reminderVisualMap: Record<ReminderTypeKey, ReminderVisual> = {
  drink: {
    type: 'drink',
    label: 'Drink reminder',
    description: 'Keep a steady hydration rhythm.',
    shortMessage: 'Have some water and relax.',
    defaultName: 'Drink reminder',
    defaultIntervalMinutes: 60,
    accent: '#2F9FD8',
    accentSoft: 'rgba(47, 159, 216, 0.18)',
    borderSoft: 'rgba(47, 159, 216, 0.26)',
    badgeBackground: 'linear-gradient(180deg, rgba(47, 159, 216, 0.18), rgba(47, 159, 216, 0.08))',
    iconAsset: reminderDrink,
    mascotAsset: getMascotAsset('classic', 'drink'),
    statusAsset: getMascotAsset('classic', 'snooze'),
  },
  rest: {
    type: 'rest',
    label: 'Rest reminder',
    description: 'Stand up and stretch for a while.',
    shortMessage: 'Stand up, stretch, and step away from the screen.',
    defaultName: 'Rest reminder',
    defaultIntervalMinutes: 50,
    defaultBreakDurationMinutes: 3,
    defaultBreakNotificationEnabled: true,
    defaultActionDurationSeconds: 180,
    accent: '#57C59A',
    accentSoft: 'rgba(87, 197, 154, 0.18)',
    borderSoft: 'rgba(87, 197, 154, 0.26)',
    badgeBackground: 'linear-gradient(180deg, rgba(87, 197, 154, 0.18), rgba(87, 197, 154, 0.08))',
    iconAsset: reminderRest,
    mascotAsset: getMascotAsset('classic', 'rest'),
    statusAsset: getMascotAsset('classic', 'snooze'),
  },
  eye_care: {
    type: 'eye_care',
    label: 'Eye care reminder',
    description: 'Look away from the screen for a moment.',
    shortMessage: 'Look 20 feet away for 20 seconds.',
    defaultName: 'Eye care reminder',
    defaultIntervalMinutes: 20,
    defaultActionDurationSeconds: 20,
    accent: '#F6B35B',
    accentSoft: 'rgba(246, 179, 91, 0.18)',
    borderSoft: 'rgba(246, 179, 91, 0.26)',
    badgeBackground: 'linear-gradient(180deg, rgba(246, 179, 91, 0.18), rgba(246, 179, 91, 0.08))',
    iconAsset: reminderEyeCare,
    mascotAsset: getMascotAsset('classic', 'eye_care'),
    statusAsset: getMascotAsset('classic', 'snooze'),
  },
  stand: {
    type: 'stand',
    label: 'Standing desk',
    description: 'Alternate sitting and standing for sit-stand desks.',
    shortMessage: 'Raise your desk and switch to standing posture.',
    defaultName: 'Standing desk',
    defaultIntervalMinutes: 60,
    defaultActionDurationSeconds: 900,
    accent: '#E26F5B',
    accentSoft: 'rgba(226, 111, 91, 0.18)',
    borderSoft: 'rgba(226, 111, 91, 0.26)',
    badgeBackground: 'linear-gradient(180deg, rgba(226, 111, 91, 0.18), rgba(226, 111, 91, 0.08))',
    iconAsset: reminderStand,
    mascotAsset: getMascotAsset('classic', 'rest'),
    statusAsset: getMascotAsset('classic', 'snooze'),
  },
  custom: {
    type: 'custom',
    label: 'Custom reminder',
    description: 'Track your own rhythm and actions.',
    shortMessage: 'Leave yourself a gentle reminder.',
    defaultName: 'Custom reminder',
    defaultIntervalMinutes: 60,
    accent: '#A095B2',
    accentSoft: 'rgba(160, 149, 178, 0.18)',
    borderSoft: 'rgba(160, 149, 178, 0.26)',
    badgeBackground: 'linear-gradient(180deg, rgba(160, 149, 178, 0.18), rgba(160, 149, 178, 0.08))',
    iconAsset: customStar,
    iconText: 'C',
  },
}

export const reminderTypeOptions = [
  reminderVisualMap.drink,
  reminderVisualMap.rest,
  reminderVisualMap.eye_care,
  reminderVisualMap.stand,
  reminderVisualMap.custom,
]

function getCustomReminderIconAsset(icon?: string): string {
  return customReminderIconMap[icon as CustomReminderIconKey] ?? customStar
}

export function getReminderVisual(type: string, icon?: string, style: MascotStyle = 'classic'): ReminderVisual {
  const visual = reminderVisualMap[type as ReminderTypeKey] ?? reminderVisualMap.custom
  if (visual.type !== 'custom') {
    const mascotKey = visual.type === 'stand' ? 'rest' : visual.type
    return {
      ...visual,
      mascotAsset: getMascotAsset(style, mascotKey),
      statusAsset: getMascotAsset(style, 'snooze'),
    }
  }

  return {
    ...visual,
    iconAsset: getCustomReminderIconAsset(icon),
  }
}

export function getLocalizedReminderVisual(type: string, language: Language, icon?: string, style: MascotStyle = 'classic'): ReminderVisual {
  const visual = getReminderVisual(type, icon, style)
  if (visual.type === 'stand') {
    const presets = messages[language].presets
    return {
      ...visual,
      label: presets.standLabel,
      description: presets.standDescription,
      shortMessage: presets.standShortMessage,
      defaultName: presets.standDefaultName,
    }
  }
  const localizedMap = messages[language].reminderTypes
  const localized = visual.type === 'eye_care'
    ? localizedMap.eyeCare
    : localizedMap[visual.type]

  return {
    ...visual,
    label: localized.label,
    description: localized.description,
    shortMessage: localized.shortMessage,
    defaultName: localized.defaultName,
    iconText: visual.type === 'custom' ? localizedMap.custom.iconText : visual.iconText,
  }
}

export function getLocalizedReminderTypeOptions(language: Language): ReminderVisual[] {
  return reminderTypeOptions.map(option => getLocalizedReminderVisual(option.type, language))
}

export { appIconMain }
