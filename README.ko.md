<p align="center">
  <img src="docs/og.png" width="640" alt="Zlack">
</p>

# Zlack

<img src="src-tauri/icons/128x128.png" width="64" align="right" alt="Zlack 아이콘">

Zlack은 비공식 Slack 데스크톱 클라이언트예요. Tauri로 만들어서 브라우저를 따로 담지 않고 운영체제의 웹뷰로 Slack을 띄워요.

[![Release](https://img.shields.io/github/v/release/sanguneo/zlack?color=36C5F0)](https://github.com/sanguneo/zlack/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-ECB22E)](LICENSE)

[English](README.md)

## 설치

[최신 릴리즈](https://github.com/sanguneo/zlack/releases/latest)에서 내 컴퓨터에 맞는 파일을 받으면 돼요.

| 운영체제 | 파일 |
| --- | --- |
| Windows (x64) | `Zlack_<버전>_x64-setup.exe` 또는 `Zlack_<버전>_x64_en-US.msi` |
| macOS 10.13 이상 (Intel, Apple Silicon 모두) | `Zlack_<버전>_universal.dmg` |
| Linux (x86_64) | `Zlack_<버전>_amd64.deb`, `Zlack-<버전>-1.x86_64.rpm`, `Zlack_<버전>_amd64.AppImage` 중 하나 |

설치한 뒤에는 같은 릴리즈 페이지에서 업데이트를 알아서 확인해요.

## 할 수 있는 일

- 워크스페이스 여러 개에 로그인해서 각각 다른 창으로 쓸 수 있어요. 최근에 쓴 두 개만 올려 두고, 나머지는 다시 들어갈 때 새로 불러와요. `Ctrl+1`부터 `Ctrl+9`까지 눌러 오가요.
- 새 메시지를 운영체제 알림으로 보여 줘요. 윈도우와 macOS에서는 알림을 누르면 그 대화로 바로 가요.
- 시스템 트레이 아이콘에 안 읽은 메시지와 멘션 상태가 표시돼요. 창을 닫아도 앱이 꺼지지 않고 트레이로 숨어요.
- `slack://open?team=...`, `slack://channel?team=...&id=...` 같은 `slack://` 링크를 열어요.
- Google은 웹뷰 안에서 로그인을 막기 때문에, Google 로그인은 기본 브라우저에서 이어서 해요.
- 이미지나 첨부 파일을 저장하기 전에 한 번 물어보고, 다운로드 폴더에 있는 파일을 덮어쓰지 않아요.
- 창을 최대화해 뒀는지 기억해요.

## CSS 바꾸기

Zlack 실행 파일과 같은 폴더에 `zlack.css` 파일을 두세요. 시작할 때 Slack 화면에 그 CSS를 넣어 주니까 보이는 건 뭐든 원하는 대로 꾸밀 수 있어요.

## 직접 빌드하기

Node.js 18 이상, Rust, 그리고 운영체제별 [Tauri 준비물](https://tauri.app/start/prerequisites/)이 있어야 해요.

```sh
npm install
npm run tauri build
```

개발용으로 띄우려면 `npm run tauri dev`, JavaScript 테스트는 `npm test`로 돌려요. `build_dist.sh`와 `build_dist.ps1`은 같은 빌드에 CI가 쓰는 패키징 단계를 더한 스크립트예요.

## 라이선스

[MIT](LICENSE)예요. Zlack은 Slack Technologies와 관계가 없어요.
