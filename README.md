# FluentOS

A Windows 11 desktop companion built with **Tauri 2**, **Rust** and **React**. FluentOS adds a set of
lightweight, Fluent-styled overlays to the Windows desktop: an app/resource drawer, a context-aware
right-click menu, a mini media player and a calendar flyout. Each one runs in a transparent,
frameless window backed by native Win32 integration.

> Version 4.2.0 · Windows 10/11 x64

## Features

- **Resource drawer:** a categorized launcher for apps, folders and system tools, with sub-groups, a
  category rail, add-app and add-system-tool dialogs, and settings.
- **Context overlay:** a smart "capsule" right-click menu with Quick Look preview, batch rename, a time
  picker and quick file actions (new file, archive/extract, copy path, and more).
- **Mini player:** a compact audio/video player with a media library and a playlist drawer.
- **Calendar flyout:** a month view with Chinese lunar dates and Japanese public holidays.
- **Native shell integration (Rust / Win32):** acrylic backdrops, app catalog and icon extraction,
  clipboard, edge drop, keyboard and mouse hooks, multi-monitor handling, taskbar and clock overlays,
  window previews, and background job progress.
- **Multilingual UI**, with a shared i18n layer for the frontend and the Rust backend.

## Tech stack

| Layer    | Technology                                                   |
| -------- | ------------------------------------------------------------ |
| Shell    | Tauri 2 (WebView2), Rust 2021, `windows` / `webview2-com`    |
| Frontend | React 18, Vite 6, Tailwind CSS 4, lucide-react               |
| Tests    | Node's built-in test runner (`node --test`)                  |

## Project structure

```text
src/                 React frontend
  drawer/            Resource / app drawer
  overlay/           Context menu, Quick Look, batch rename, calendar flyout
  player/            Mini player and library
  calendar/          Lunar calendar and holiday logic
  shared/, i18n/     Shared helpers and translations
src-tauri/           Rust backend (Tauri commands, state, Win32 integration in src/win32/)
```

## Getting started

Prerequisites: Node.js 20+, the Rust stable toolchain (MSVC), and the Microsoft Edge WebView2 Runtime.

```powershell
npm install
npm run tauri:dev     # run in development mode
npm test              # run the frontend unit tests
npm run tauri:build   # build a release bundle
```

---

## 日本語の概要

FluentOS は Tauri 2・Rust・React で構築した Windows 11 向けデスクトップ拡張アプリです。
アプリ／リソースドロワー、状況に応じた右クリックメニュー（クイックルック、一括リネーム）、
ミニメディアプレーヤー、旧暦と日本の祝日に対応したカレンダーを、Fluent デザインの
透過オーバーレイとして提供します。Win32 API とネイティブに連携し、軽快に動作します。
