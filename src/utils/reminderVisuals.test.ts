import { describe, expect, it } from 'vitest'
import { getReminderVisual, reminderTypeOptions } from './reminderVisuals'

describe('reminderVisuals', () => {
  it('returns stable preset options in display order', () => {
    expect(reminderTypeOptions.map(option => option.type)).toEqual([
      'drink',
      'rest',
      'eye_care',
      'stand',
      'custom',
    ])
  })

  it('falls back to custom visual for unknown types', () => {
    expect(getReminderVisual('unknown').type).toBe('custom')
    expect(getReminderVisual('unknown').iconAsset).toBeTruthy()
  })

  it('uses the saved icon variant for custom reminders', () => {
    const leafIcon = getReminderVisual('custom', 'custom_leaf').iconAsset
    const starIcon = getReminderVisual('custom', 'custom_star').iconAsset

    expect(leafIcon).not.toBe(starIcon)
  })

  it('keeps drink reminder defaults aligned with hourly hydration rhythm', () => {
    const drink = getReminderVisual('drink')

    expect(drink.defaultIntervalMinutes).toBe(60)
  })

  it('keeps rest reminder defaults aligned with break countdown flow', () => {
    const rest = getReminderVisual('rest')

    expect(rest.defaultIntervalMinutes).toBe(50)
    expect(rest.defaultBreakDurationMinutes).toBe(3)
    expect(rest.defaultBreakNotificationEnabled).toBe(true)
    expect(rest.defaultActionDurationSeconds).toBe(180)
    expect(rest.shortMessage).toBe('Stand up, stretch, and step away from the screen.')
  })

  it('provides standing desk preset defaults with 15 minute countdown', () => {
    const stand = getReminderVisual('stand')

    expect(stand.defaultIntervalMinutes).toBe(60)
    expect(stand.defaultActionDurationSeconds).toBe(900)
    expect(stand.iconAsset).toBeTruthy()
    expect(stand.mascotAsset).toBeTruthy()
  })

  it('keeps eye care reminder defaults aligned with 20-20-20 flow', () => {
    const eyeCare = getReminderVisual('eye_care')

    expect(eyeCare.defaultIntervalMinutes).toBe(20)
    expect(eyeCare.defaultActionDurationSeconds).toBe(20)
  })
})
