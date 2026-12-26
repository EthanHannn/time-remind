import type { PlatformCapabilities } from '../types/platform'
import { computed, shallowRef } from 'vue'
import { getPlatformCapabilities } from '../api/platform'
import { useI18n } from '../i18n'

export function usePlatformCapabilities() {
  const { t, formatError } = useI18n()
  const capabilities = shallowRef<PlatformCapabilities | null>(null)
  const platformError = shallowRef('')
  const platformCapabilitiesLoaded = computed(() => capabilities.value !== null)
  const supportsAutostart = computed(() => capabilities.value?.supportsAutostart ?? false)
  const supportsSilentStart = computed(() => capabilities.value?.supportsSilentStart ?? false)
  const supportsFullscreenDetection = computed(() => capabilities.value?.supportsFullscreenDetection ?? false)
  const supportsLockDetection = computed(() => capabilities.value?.supportsLockDetection ?? false)
  const supportsTray = computed(() => capabilities.value?.supportsTray ?? false)
  const platformStatusDescription = computed(() => {
    if (!capabilities.value)
      return platformError.value || t('settings.platformCapabilityLoading')
    return t(capabilities.value.isVerifiedReleasePlatform ? 'settings.platformCapabilityVerified' : 'settings.platformCapabilityLimited')
  })

  async function loadPlatformCapabilities() {
    // 探测仅决定控件是否可用，不改写从其他平台带来的偏好。
    platformError.value = ''
    try {
      capabilities.value = await getPlatformCapabilities()
    }
    catch (error) {
      capabilities.value = null
      platformError.value = t('settings.platformCapabilityLoadFailed', { error: formatError(error) })
    }
  }
  return {
    platformError,
    platformCapabilitiesLoaded,
    platformStatusDescription,
    supportsAutostart,
    supportsSilentStart,
    supportsFullscreenDetection,
    supportsLockDetection,
    supportsTray,
    loadPlatformCapabilities,
  }
}
