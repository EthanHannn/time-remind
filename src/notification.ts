import { createApp } from 'vue'
import NotificationApp from './NotificationApp.vue'
import './assets/styles'

createApp(NotificationApp, {
  preview: new URLSearchParams(window.location.search).get('preview') === 'true',
}).mount('#notification')
