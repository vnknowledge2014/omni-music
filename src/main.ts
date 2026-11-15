import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'

const app = mount(App, {
  target: document.getElementById('app')!,
})

// Prevent default browser context menu in production for a native feel,
// while preserving native cut/copy/paste inside text inputs and editable elements.
if (import.meta.env.PROD) {
  document.addEventListener(
    'contextmenu',
    (e) => {
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.isContentEditable ||
          target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          Boolean(target.closest?.('input, textarea, [contenteditable="true"]')))
      ) {
        return;
      }
      e.preventDefault();
    },
    { capture: true },
  );
}

export default app
