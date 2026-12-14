import React from 'react';
import { createRoot } from 'react-dom/client';
import './index.css';

// FluentOS v3.1 has exactly three windows:
// `?view=drawer` (or no view) → `app-drawer` edge-categorized launcher.
// `?view=overlay`             → `context-overlay` Smart Capsule right-click menu.
// `?view=player`              → `mini-player` edge-docked local audio / video card.
// `?prototype=1`              → Phase 0 web prototype (visual reference, untouched).
const params = new URLSearchParams(window.location.search);
const root = createRoot(document.getElementById('root'));

if (params.get('prototype') === '1') {
  document.documentElement.classList.add('prototype');
  import('./FluentOS.jsx').then(({ default: FluentOS }) => root.render(<FluentOS />));
} else if (params.get('view') === 'overlay') {
  document.documentElement.classList.add('overlay');
  import('./overlay/ContextOverlay.jsx').then(({ default: ContextOverlay }) => root.render(<ContextOverlay />));
} else if (params.get('view') === 'player') {
  document.documentElement.classList.add('player');
  import('./player/MiniPlayer.jsx').then(({ default: MiniPlayer }) => root.render(<MiniPlayer />));
} else {
  document.documentElement.classList.add('drawer');
  import('./drawer/AppDrawer.jsx').then(({ default: AppDrawer }) => root.render(<AppDrawer />));
}
