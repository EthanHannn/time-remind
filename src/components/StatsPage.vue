<script setup lang="ts">
import type { MascotStyle } from '../utils/mascotStyles'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { computed, onMounted, onUnmounted, shallowRef, useTemplateRef } from 'vue'
import { useModalFocus } from '../composables/useModalFocus'
import { useI18n } from '../i18n'
import { getMascotAsset } from '../utils/mascotStyles'
import { getLocalizedReminderVisual } from '../utils/reminderVisuals'
import AppIcon from './AppIcon.vue'
import CompletionDoughnut from './charts/CompletionDoughnut.vue'
import TrendChart from './charts/TrendChart.vue'
import '../utils/chartSetup'

const props = withDefaults(defineProps<{
  mascotStyle?: MascotStyle
}>(), {
  mascotStyle: 'classic',
})

const emit = defineEmits<{
  close: []
}>()
useModalFocus(useTemplateRef<HTMLElement>('dialog'), () => emit('close'))
const emptyMascotAsset = computed(() => getMascotAsset(props.mascotStyle, 'snooze'))

interface ReminderStat {
  reminder_id: string
  name: string
  icon: string
  reminder_type: string
  completed_count: number
  total_count: number
}

interface TrendStat {
  date: string
  completed_count: number
  total_count: number
}

interface StreakInfo {
  reminder_id: string
  name: string
  icon: string
  reminder_type: string
  current_streak: number
  max_streak: number
}

const dailyStats = shallowRef<ReminderStat[]>([])
const trendStats = shallowRef<TrendStat[]>([])
const streakStats = shallowRef<StreakInfo[]>([])
const selectedDays = shallowRef(7)
const loading = shallowRef(true)
const error = shallowRef('')
let snapshotDay: string | undefined
let requestId = 0
let disposed = false
let unlisten: (() => void) | undefined
const { locale, t, formatError, number } = useI18n()

const hasOverviewData = computed(() => {
  return dailyStats.value.some(stat => stat.total_count > 0)
    || streakStats.value.some(streak => streak.current_streak > 0 || streak.max_streak > 0)
    || trendStats.value.some(stat => stat.total_count > 0)
})

onMounted(async () => {
  const stop = await listen('reminders:changed', () => {
    void loadStats()
  })
  if (disposed) {
    stop()
    return
  }
  unlisten = stop
  await loadStats()
})

onUnmounted(() => {
  disposed = true
  requestId++
  unlisten?.()
})

async function loadStats(scope: 'all' | 'trend' = 'all'): Promise<void> {
  if (disposed)
    return
  const request = ++requestId
  const days = selectedDays.value
  const today = new Date().toDateString()
  if (scope === 'all')
    snapshotDay = undefined
  loading.value = true
  try {
    const snapshot = scope === 'all'
      ? await invoke<{ daily: ReminderStat[], trend: TrendStat[], streaks: StreakInfo[] }>('get_statistics', { days })
      : undefined
    const trend = snapshot ? snapshot.trend : await invoke<TrendStat[]>('get_trend_stats', { days })
    if (request !== requestId)
      return
    // 本地日界可能落在请求期间，今日统计和趋势必须属于同一天。
    if (today !== new Date().toDateString())
      return loadStats()
    if (snapshot) {
      dailyStats.value = snapshot.daily
      streakStats.value = snapshot.streaks
      snapshotDay = today
    }
    error.value = ''
    if (days !== selectedDays.value)
      return loadStats('trend')
    trendStats.value = trend
  }
  catch (err) {
    if (request === requestId)
      error.value = t('feedback.failed', { error: formatError(err) })
  }
  finally {
    if (request === requestId)
      loading.value = false
  }
}

function changeDays(days: number) {
  const sameDay = snapshotDay === new Date().toDateString()
  if (days === selectedDays.value && sameDay && !error.value)
    return
  selectedDays.value = days
  // 完整快照返回后再补读最新区间，切换天数不能覆盖正在刷新的今日统计。
  if (loading.value && !snapshotDay)
    return
  void loadStats(sameDay && !error.value ? 'trend' : 'all')
}

function getCompletionRate(completed: number, total: number): number {
  if (total === 0)
    return 0

  return Math.round((completed / total) * 100)
}

function getVisual(type: string, icon?: string) {
  return getLocalizedReminderVisual(type, locale.value, icon)
}

function getTypeCssVars(type: string) {
  const key = type === 'drink' ? 'drink' : type === 'rest' ? 'rest' : type === 'eye_care' ? 'eye-care' : type === 'stand' ? 'stand' : 'custom'
  return {
    accent: `var(--type-${key})`,
    soft: `var(--type-${key}-soft)`,
  }
}
</script>

<template>
  <div class="stats-overlay" @click.self="emit('close')">
    <div ref="dialog" class="stats-container" role="dialog" aria-modal="true" :aria-label="t('stats.title')" tabindex="-1">
      <div class="stats-header">
        <div>
          <h2 class="stats-title">
            {{ t('stats.title') }}
          </h2>
          <p class="stats-subtitle">
            {{ t('stats.subtitle') }}
          </p>
        </div>

        <button class="close-button" type="button" :aria-label="t('common.close')" @click="emit('close')">
          <AppIcon name="close" />
        </button>
      </div>

      <div class="stats-content">
        <p v-if="error" class="stats-feedback stats-feedback-error" role="alert">
          <span>{{ error }}</span>
          <button class="stats-retry-button" type="button" @click="loadStats()">
            {{ t('feedback.retry') }}
          </button>
        </p>
        <p v-if="loading" class="stats-feedback" role="status">
          {{ t('feedback.loading') }}
        </p>
        <div v-if="!loading && !error && !hasOverviewData" class="stats-empty">
          <img :src="emptyMascotAsset" :alt="t('stats.emptyAlt')" class="stats-empty-image">
          <h3 class="stats-empty-title">
            {{ t('stats.emptyTitle') }}
          </h3>
          <p class="stats-empty-description">
            {{ t('stats.emptyDescription') }}
          </p>
        </div>

        <template v-if="hasOverviewData">
          <section class="stats-section">
            <div class="section-heading">
              <h3 class="section-title">
                {{ t('stats.today') }}
              </h3>
            </div>

            <div class="daily-overview">
              <div class="daily-stats">
                <article
                  v-for="stat in dailyStats"
                  :key="stat.reminder_id"
                  class="stat-card"
                >
                  <div class="stat-visual" :style="{ '--stat-accent': getTypeCssVars(stat.reminder_type).soft }">
                    <img
                      v-if="getVisual(stat.reminder_type, stat.icon).iconAsset"
                      :src="getVisual(stat.reminder_type, stat.icon).iconAsset"
                      :alt="stat.name"
                      class="stat-image"
                    >
                  </div>

                  <div class="stat-info">
                    <div class="stat-row">
                      <span class="stat-name">{{ stat.name }}</span>
                      <span class="stat-rate">{{ number(stat.total_count ? stat.completed_count / stat.total_count : 0, { style: 'percent', maximumFractionDigits: 0 }) }}</span>
                    </div>

                    <div class="progress-bar">
                      <div
                        class="progress-fill"
                        :style="{
                          width: `${getCompletionRate(stat.completed_count, stat.total_count)}%`,
                          background: getTypeCssVars(stat.reminder_type).accent,
                        }"
                      />
                    </div>

                    <div class="stat-foot">
                      <span>{{ number(stat.completed_count) }}/{{ number(stat.total_count) }}</span>
                      <span>{{ getVisual(stat.reminder_type, stat.icon).description }}</span>
                    </div>
                  </div>
                </article>
              </div>

              <div v-if="dailyStats.length > 0" class="daily-doughnut">
                <CompletionDoughnut :daily-stats="dailyStats" />
              </div>
            </div>
          </section>

          <section class="stats-section">
            <div class="section-heading">
              <h3 class="section-title">
                {{ t('stats.streak') }}
              </h3>
            </div>

            <div class="streak-grid">
              <article
                v-for="streak in streakStats"
                :key="streak.reminder_id"
                class="streak-card"
              >
                <div class="streak-visual" :style="{ '--streak-accent': getTypeCssVars(streak.reminder_type).soft }">
                  <img
                    v-if="getVisual(streak.reminder_type, streak.icon).iconAsset"
                    :src="getVisual(streak.reminder_type, streak.icon).iconAsset"
                    :alt="streak.name"
                    class="streak-image"
                  >
                </div>

                <div class="streak-copy">
                  <span class="streak-name">{{ streak.name }}</span>
                  <div class="streak-metrics">
                    <div class="streak-metric">
                      <span class="metric-value">{{ number(streak.current_streak) }}</span>
                      <span class="metric-label">{{ t('stats.currentStreak') }}</span>
                    </div>
                    <div class="streak-metric">
                      <span class="metric-value">{{ number(streak.max_streak) }}</span>
                      <span class="metric-label">{{ t('stats.maxStreak') }}</span>
                    </div>
                  </div>
                </div>
              </article>
            </div>
          </section>

          <section class="stats-section">
            <div class="section-heading section-heading-split">
              <h3 class="section-title">
                {{ t('stats.trend') }}
              </h3>

              <div class="trend-selector">
                <button
                  class="trend-button"
                  :class="{ 'trend-button-active': selectedDays === 7 }"
                  type="button"
                  @click="changeDays(7)"
                >
                  {{ t('stats.sevenDays') }}
                </button>
                <button
                  class="trend-button"
                  :class="{ 'trend-button-active': selectedDays === 30 }"
                  type="button"
                  @click="changeDays(30)"
                >
                  {{ t('stats.thirtyDays') }}
                </button>
              </div>
            </div>

            <div class="trend-panel">
              <TrendChart v-if="trendStats.length > 0" :trend-stats="trendStats" />
              <div v-else class="empty-inline">
                {{ t('stats.emptyTrend') }}
              </div>
            </div>
          </section>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.stats-overlay {
  position: fixed;
  inset: 0;
  z-index: 100;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  background: rgba(7, 10, 16, 0.48);
  backdrop-filter: blur(8px);
}

.stats-container {
  width: min(100%, 760px);
  max-height: 88vh;
  overflow: hidden;
  border-radius: 22px;
  border: 1px solid var(--border-color);
  background: var(--app-shell-bg);
  box-shadow: var(--shadow-md);
  display: flex;
  flex-direction: column;
}

.stats-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 20px 22px 16px;
  border-bottom: 1px solid var(--border-color);
}

.stats-title {
  margin: 0;
  font-size: 22px;
  font-weight: 700;
  color: var(--text-primary);
}

.stats-subtitle {
  margin: 6px 0 0;
  font-size: 13px;
  color: var(--text-secondary);
}

.close-button {
  width: 36px;
  height: 36px;
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 12px;
  color: var(--text-secondary);
  background: var(--bg-secondary);
  transition: transform 0.2s ease, background-color 0.2s ease, color 0.2s ease;
}

.close-button:hover {
  color: var(--text-primary);
  background: var(--bg-tertiary);
}

.close-button:active {
  transform: scale(0.94);
}

.close-symbol {
  font-size: 20px;
  line-height: 1;
}

.stats-content {
  padding: 0 24px 24px;
  overflow-y: auto;
}

.stats-feedback {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 16px;
  padding: 10px 14px;
  border-radius: 12px;
  border: 1px solid var(--border-color);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: 13px;
}

.stats-feedback-error {
  border-color: var(--color-danger-soft);
  background: var(--color-danger-soft);
  color: var(--color-danger);
}

.stats-retry-button {
  flex-shrink: 0;
  padding: 5px 12px;
  border-radius: 8px;
  background: var(--bg-primary);
  border: 1px solid var(--border-color);
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
}

.stats-retry-button:hover {
  border-color: var(--color-primary);
}

.stats-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  padding: 36px 20px 28px;
}

.stats-empty-image {
  width: min(176px, 56%);
  margin-bottom: 16px;
  object-fit: contain;
}

.stats-empty-title {
  margin: 0;
  font-size: 22px;
  color: var(--text-primary);
}

.stats-empty-description {
  margin: 8px 0 0;
  max-width: 420px;
  color: var(--text-secondary);
  font-size: 14px;
  line-height: 1.7;
}

.stats-section {
  padding-top: 22px;
}

.section-heading {
  margin-bottom: 16px;
}

.section-heading-split {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.section-title {
  margin: 0;
  font-size: 16px;
  font-weight: 700;
  color: var(--text-secondary);
}

.daily-overview {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 18px;
}

@media (min-width: 680px) {
  .daily-overview {
    grid-template-columns: minmax(0, 1fr) 240px;
    align-items: center;
  }
}

.daily-stats,
.streak-grid {
  display: grid;
  gap: 12px;
}

.stat-card,
.streak-card {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 14px;
  border-radius: 16px;
  border: 1px solid var(--border-color);
  background: var(--card-surface);
}

.stat-visual,
.streak-visual {
  width: 52px;
  height: 52px;
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 16px;
  background: var(--stat-accent, var(--streak-accent));
}

.stat-image,
.streak-image {
  width: 34px;
  height: 34px;
  object-fit: contain;
}

.stat-info,
.streak-copy {
  min-width: 0;
  flex: 1;
}

.stat-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.stat-name,
.streak-name {
  font-size: 14px;
  font-weight: 700;
  color: var(--text-primary);
}

.stat-rate {
  font-size: 12px;
  font-weight: 700;
  color: var(--text-secondary);
}

.progress-bar {
  height: 8px;
  margin-top: 10px;
  overflow: hidden;
  border-radius: 999px;
  background: var(--bg-secondary);
}

.progress-fill {
  height: 100%;
  border-radius: inherit;
  transition: width 0.3s ease;
}

.stat-foot {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  margin-top: 8px;
  font-size: 12px;
  color: var(--text-secondary);
}

.daily-doughnut {
  width: 100%;
  max-width: 240px;
  justify-self: center;
}

.streak-metrics {
  display: flex;
  gap: 18px;
  margin-top: 8px;
}

.streak-metric {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.metric-value {
  font-size: 22px;
  font-weight: 700;
  color: var(--text-primary);
  letter-spacing: -0.03em;
}

.metric-label {
  font-size: 12px;
  color: var(--text-secondary);
}

.trend-selector {
  display: flex;
  gap: 8px;
}

.trend-button {
  padding: 6px 12px;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--card-surface);
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
}

.trend-button-active {
  background: var(--color-primary);
  color: var(--color-primary-contrast);
  border-color: transparent;
}

.trend-panel {
  min-height: 220px;
  border-radius: 16px;
  border: 1px solid var(--border-color);
  background: var(--card-surface);
  padding: 10px 8px 6px;
}

.empty-inline {
  min-height: 200px;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 14px;
  color: var(--text-secondary);
}
</style>
