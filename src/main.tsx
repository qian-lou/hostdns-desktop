import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { isTauriRuntime } from './lib/bridge';
import './index.css';

// macOS draws the traffic lights over the app; leave room for them.
// macOS 的窗口按钮叠加在界面上，需要预留位置。
if (isTauriRuntime && navigator.userAgent.includes('Mac')) {
  document.documentElement.dataset.titlebar = 'overlay';
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
