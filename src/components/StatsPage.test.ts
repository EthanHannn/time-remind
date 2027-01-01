// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import { useI18n } from '../i18n'
import StatsPage from './StatsPage.vue'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }))
const trend = (count: number) => [{ date: '2026-12-31', completed_count: count, total_count: count }]
const snapshot = (count: number) => ({ daily: [{ reminder_id: 'one', name: 'One', reminder_type: 'drink', icon: 'drink', completed_count: count, total_count: count }], trend: trend(count), streaks: [] })
const render = () => mount(StatsPage, { global: { stubs: { CompletionDoughnut: true, TrendChart: true } } })

afterEach(() => {
  vi.clearAllMocks()
  vi.useRealTimers()
})

it('loads only the selected trend, skips repeated clicks and ignores older responses', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(1))
  const wrapper = render()
  await flushPromises()
  let resolveOld!: (value: unknown) => void
  vi.mocked(invoke).mockImplementationOnce(() => new Promise((resolve) => {
    resolveOld = resolve
  })).mockResolvedValueOnce(trend(3))
  await wrapper.findAll('.trend-button')[0]!.trigger('click')
  await wrapper.findAll('.trend-button')[1]!.trigger('click')
  await wrapper.findAll('.trend-button')[1]!.trigger('click')
  await wrapper.findAll('.trend-button')[0]!.trigger('click')
  await flushPromises()
  resolveOld(trend(2))
  await flushPromises()
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ['get_statistics', { days: 7 }],
    ['get_trend_stats', { days: 30 }],
    ['get_trend_stats', { days: 7 }],
  ])
  expect(wrapper.getComponent({ name: 'TrendChart' }).props('trendStats')).toEqual(trend(3))
  expect(wrapper.get('.stat-foot').text()).toContain('1/1')
  wrapper.unmount()
})

it('preserves a full refresh during range changes and ignores obsolete trends', async () => {
  let resolveOld!: (value: unknown) => void
  let resolveRefresh!: (value: unknown) => void
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(1)).mockImplementationOnce(() => new Promise((resolve) => {
    resolveOld = resolve
  })).mockImplementationOnce(() => new Promise((resolve) => {
    resolveRefresh = resolve
  })).mockResolvedValueOnce(trend(4))
  const wrapper = render()
  await flushPromises()
  await wrapper.findAll('.trend-button')[1]!.trigger('click')
  const changed = vi.mocked(listen).mock.calls[0]![1]
  changed({ event: 'reminders:changed', id: 1, payload: null })
  await wrapper.findAll('.trend-button')[0]!.trigger('click')
  expect(invoke).toHaveBeenCalledTimes(3)
  resolveRefresh(snapshot(3))
  await flushPromises()
  resolveOld(trend(2))
  await flushPromises()
  expect(vi.mocked(invoke).mock.calls.slice(2)).toEqual([
    ['get_statistics', { days: 30 }],
    ['get_trend_stats', { days: 7 }],
  ])
  expect(wrapper.get('.stat-foot').text()).toContain('3/3')
  expect(wrapper.getComponent({ name: 'TrendChart' }).props('trendStats')).toEqual(trend(4))
  wrapper.unmount()
  changed({ event: 'reminders:changed', id: 2, payload: null })
  expect(invoke).toHaveBeenCalledTimes(4)
})

it('refreshes the full snapshot when the local day changes before or during a range request', async () => {
  vi.useFakeTimers({ toFake: ['Date'] })
  vi.setSystemTime(new Date(2026, 11, 30, 23, 59))
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(1)).mockResolvedValueOnce(snapshot(2)).mockImplementationOnce(async () => {
    vi.setSystemTime(new Date(2027, 0, 1, 0, 1))
    return trend(9)
  }).mockResolvedValueOnce(snapshot(3))
  const wrapper = render()
  await flushPromises()
  vi.setSystemTime(new Date(2026, 11, 31, 23, 59))
  await wrapper.findAll('.trend-button')[1]!.trigger('click')
  await flushPromises()
  expect(invoke).toHaveBeenLastCalledWith('get_statistics', { days: 30 })
  expect(wrapper.get('.stat-foot').text()).toContain('2/2')
  await wrapper.findAll('.trend-button')[0]!.trigger('click')
  await flushPromises()
  expect(invoke).toHaveBeenNthCalledWith(3, 'get_trend_stats', { days: 7 })
  expect(invoke).toHaveBeenLastCalledWith('get_statistics', { days: 7 })
  expect(wrapper.getComponent({ name: 'TrendChart' }).props('trendStats')).toEqual(trend(3))
  expect(wrapper.get('.stat-foot').text()).toContain('3/3')
  wrapper.unmount()
})

it('retries a failed trend request with a complete snapshot', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(1)).mockRejectedValueOnce('disk unavailable').mockResolvedValueOnce(snapshot(3))
  const wrapper = render()
  await flushPromises()
  await wrapper.findAll('.trend-button')[1]!.trigger('click')
  await flushPromises()
  await wrapper.get('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(invoke).toHaveBeenLastCalledWith('get_statistics', { days: 30 })
  expect(wrapper.find('.stat-foot').text()).toContain('3/3')
  wrapper.unmount()
})

it('distinguishes a load failure from no statistics and supports retry', async () => {
  vi.mocked(invoke).mockRejectedValueOnce('disk unavailable').mockResolvedValueOnce(snapshot(1))
  const wrapper = render()
  await flushPromises()
  expect(wrapper.find('[role="alert"]').text()).toContain(useI18n().t('operations.unexpected'))
  expect(wrapper.find('.stats-empty').exists()).toBe(false)
  await wrapper.find('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('.stat-foot').text()).toContain('1/1')
  wrapper.unmount()
})
