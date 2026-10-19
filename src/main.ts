import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'

const app = mount(App, {
  target: document.getElementById('app')!,
})

// Prevent default browser context menu in production for a native feel
if (import.meta.env.PROD) {
  document.addEventListener('contextmenu', e => e.preventDefault(), { capture: true });
}

export default app
