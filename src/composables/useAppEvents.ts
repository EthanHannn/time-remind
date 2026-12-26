import type { EventCallback, EventName, UnlistenFn } from '@tauri-apps/api/event'
import { listen } from '@tauri-apps/api/event'
import { onUnmounted } from 'vue'
import { withTimeout } from '../utils/withTimeout'

type Subscribe = <T>(name: EventName, callback: EventCallback<T>) => Promise<void>

// 每次连接单独管理订阅，超时、重连或卸载后才返回的监听器也会清理。
export function useAppEvents(timeoutMessage: () => string, registerListener: typeof listen = listen) {
  let generation = 0
  let controller = new AbortController()
  const cleanups: UnlistenFn[] = []

  function disconnect() {
    generation++
    controller.abort()
    for (const cleanup of cleanups.splice(0))
      cleanup()
  }

  async function connect(register: (subscribe: Subscribe) => Promise<unknown>) {
    disconnect()
    controller = new AbortController()
    const attempt = generation
    const subscribe: Subscribe = async <T>(name: EventName, callback: EventCallback<T>) => {
      const cleanup = await registerListener<T>(name, (event) => {
        if (attempt === generation)
          callback(event)
      })
      if (attempt !== generation)
        cleanup()
      else
        cleanups.push(cleanup)
    }
    try {
      await withTimeout(register(subscribe), timeoutMessage(), controller.signal)
    }
    catch (error) {
      if (attempt === generation)
        disconnect()
      throw error
    }
  }

  onUnmounted(disconnect)
  return { connect }
}
