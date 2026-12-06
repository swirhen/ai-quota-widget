# AGENTS.md

## 概要

Claude Pro・Google Antigravity・Gemini（Web版）・Codex（OpenAI）の利用クォータを常時表示する Windows デスクトップ常駐ウィジェット（Tauri v2 + Vite / TypeScript）。ローカル PC 専用アプリであり、本番サーバーへのデプロイはない。

## 構成

- `index.html`, `src/` — フロントエンド（素の HTML/CSS/TypeScript。フレームワーク不使用）
- `src-tauri/src/lib.rs` — Tauri コマンド、システムトレイ、単一起動（`tauri-plugin-single-instance`）、作業領域クランプ・下端固定リサイズ・下端アンカー位置記憶、Gemini Web 取得用サブ WebView 管理
- `src-tauri/src/models.rs`, `state.rs` — 共通データモデルと設定ファイル（`%APPDATA%\ai-quota-widget\settings.json`）の読み書き
- `src-tauri/src/providers/claude.rs` — `%USERPROFILE%\.claude\.credentials.json` の OAuth トークンで `https://api.anthropic.com/api/oauth/usage` から 5時間枠・週間枠を取得（期限切れ・401 時は `https://platform.claude.com/v1/oauth/token` へ `refreshToken` で自動更新し `.credentials.json` へ書き戻す）
- `src-tauri/src/providers/antigravity.rs` — `%USERPROFILE%\.gemini\antigravity\daemon\*.json`（またはプロセス探索フォールバック）から起動中の Antigravity Language Server を検出し、`GetUserStatus` / `RetrieveUserQuotaSummary` RPC で `Gemini` と `Claude + GPT` の 5時間枠・週間枠を取得
- `src-tauri/src/providers/gemini_web.rs` — サブ WebView で `https://gemini.google.com/usage` を読み込み、現在の使用量・週間枠を抽出
- `src-tauri/src/providers/codex.rs` — `%USERPROFILE%\.codex\auth.json` の ChatGPT OAuth トークンで `https://chatgpt.com/backend-api/wham/usage` から 5時間枠・週間枠を取得
- `scripts/run-cargo.mjs` — OneDrive 同期との競合を避けるため、`CARGO_TARGET_DIR` を `%USERPROFILE%\.cargo-target\ai-quota-widget` に向けて Tauri / Cargo コマンドを実行するラッパー

## 開発・ビルドコマンド

すべて `ai-quota-widget/` 直下で実行する。

- 開発起動: `npm run tauri dev`
- フロントエンド型チェック・ビルド: `npm run build`
- Rust ユニットテスト: `npm run test:rust`
- ローカルインストーラー（NSIS）＋単体 `.exe` ビルド: `.\build.ps1`（出力先: `%USERPROFILE%\.cargo-target\ai-quota-widget\release\`）
- 単体 `.exe` のみビルド: `npm run build:exe`
- GitHub リリース作成: `.\release.ps1 <バージョン>`（バージョン更新・コミット・`v<バージョン>` タグ push を行い、`.github/workflows/release.yml` がインストーラーと単体 `.exe` をビルドして Releases に公開）

## 注意事項

- 認証トークンやセッション情報をリポジトリに含めないこと。ローカルの認証ファイルは読み取り専用で参照する。
- Claude / Antigravity いずれも非公式の内部エンドポイントに依存しているため、仕様変更時は `providers/claude.rs` または `providers/antigravity.rs` のパーサとユニットテストを合わせて更新する。
- `cargo` を直接叩くと OneDrive 配下に `src-tauri/target` が作られるため、原則 `npm run` スクリプト（`scripts/run-cargo.mjs` 経由）を使うこと。
