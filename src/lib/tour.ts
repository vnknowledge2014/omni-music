import { driver, type DriveStep } from 'driver.js';
import 'driver.js/dist/driver.css';
import { i18n } from './i18n/index.svelte.ts';
import { askHuman } from './dialogs.svelte.ts';
import { isTauri } from './backend';
import { safeLocalGet, safeLocalSet } from './storage';

export function initTour() {
  const hasCompletedTour = safeLocalGet('omni_tour_completed');
  if (hasCompletedTour) return;

  const finish = () => {
    safeLocalSet('omni_tour_completed', 'true');
    driverObj.destroy();
  };

  const driverObj = driver({
    showProgress: true,
    animate: true,
    doneBtnText: i18n.t('tour.done'),
    nextBtnText: i18n.t('tour.next'),
    prevBtnText: i18n.t('tour.prev'),
    onDestroyStarted: () => {
      // On the last step there is nothing to skip, so close straight away.
      if (!driverObj.hasNextStep()) {
        finish();
        return;
      }
      // The in-app dialog is asynchronous, so the tour stays open until the
      // answer arrives. `window.confirm` was both foreign-looking and — in the
      // Tauri WebView — self-answering, which skipped the tour on its own.
      void askHuman(i18n.t('tour.skip_confirm'), {
        title: i18n.t('tour.skip_title'),
        okLabel: i18n.t('tour.skip_ok'),
        cancelLabel: i18n.t('tour.continue'),
      }).then((skip) => {
        if (skip) finish();
      });
    },
    steps: [
      {
        element: '#tour-sidebar',
        popover: {
          title: i18n.t('tour.sidebar_title'),
          description: i18n.t('tour.sidebar_desc'),
          side: "right",
          align: 'start'
        }
      },
      {
        element: '#tour-download',
        popover: {
          title: i18n.t('tour.download_title'),
          description: i18n.t('tour.download_desc'),
          side: "right",
          align: 'start'
        }
      },
      {
        element: '#tour-omni-pane',
        popover: {
          title: i18n.t('tour.agent_title'),
          description: i18n.t('tour.agent_desc'),
          side: "left",
          align: 'start'
        }
      },
      {
        element: '#tour-player-bar',
        popover: {
          title: i18n.t('tour.player_title'),
          description: i18n.t('tour.player_desc'),
          side: "top",
          align: 'center'
        }
      },
      ...(isTauri() ? [{
        element: '#tour-shazam',
        popover: {
          title: i18n.t('tour.shazam_title'),
          description: i18n.t('tour.shazam_desc'),
          side: 'right' as const,
          align: 'start' as const
        }
      } as DriveStep] : []),
      {
        element: '#tour-ai-spaces',
        popover: {
          title: i18n.t('tour.spaces_title'),
          description: i18n.t('tour.spaces_desc'),
          side: 'bottom',
          align: 'center'
        }
      },
      {
        element: '#tour-context-menu',
        popover: {
          title: i18n.t('tour.context_title'),
          description: i18n.t('tour.context_desc'),
          side: 'bottom',
          align: 'center'
        }
      }
    ]
  });

  // Small delay to ensure all DOM elements are fully mounted
  setTimeout(() => {
    driverObj.drive();
  }, 1000);
}
