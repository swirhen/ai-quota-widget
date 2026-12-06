# AI Quota Widget

Claude Pro・Google Antigravity・Gemini（Web版 Google AI Pro）・Codex（OpenAI）のクォータ残量とリセット時刻をデスクトップ上で常時確認できる、軽量な Windows 常駐ウィジェットです（Tauri v2 製）。

## 主な機能

- **Claude Pro**：5時間枠・週間枠の残量とリセットまでのカウントダウンを表示（オレンジ × 白）
- **Antigravity**：Gemini プールの5時間枠・週間枠を常時表示し、カードクリックで `Claude + GPT` プールの5時間枠・週間枠を展開（Google ブルー × 白）
- **Gemini（Web版）**：`https://gemini.google.com/usage` から現在の使用量・週間枠を取得（初回のみカードクリックで Google ログイン、以後は裏で自動更新。ブルー〜パープル × 白）
- **Codex（OpenAI）**：5時間枠・週間枠（プランにより週間枠のみ）を表示（エメラルドグリーン × 白）
- **デスクトップ常駐 UI**：
  - 歯車メニューから **不透明度（25%〜100%）** と **表示するサービスの ON/OFF チェックボックス** を設定可能（マウスオーバーで不透明 100%）
  - 画面端クランプ（タスクバーの上で停止）＋ 下端固定リサイズ
  - ウィンドウ位置（下端アンカー対応）・最前面固定・不透明度・表示サービスを `%APPDATA%\ai-quota-widget\settings.json` に自動保存
  - `−` ボタンで一時非表示、タスクトレイアイコンまたは実行ファイル再起動で最前面へ復帰
- **自動更新**：5分ごとにバックグラウンド取得（カウントダウン表示は毎分更新）

## 前提条件

- **Windows 10 / 11**（WebView2 ランタイム）
- **Claude Pro**：[Claude Code](https://docs.anthropic.com/en/docs/claude-code) でログイン済みであること（`%USERPROFILE%\.claude\.credentials.json` を参照）
- **Antigravity**：Antigravity IDE / デスクトップアプリが起動中であること（`%USERPROFILE%\.gemini\antigravity\daemon\*.json` 経由でローカル Language Server に接続）
- **Gemini（Web版）**：ウィジェット内の Gemini カードから Google アカウントでログイン（初回のみ）
- **Codex（OpenAI）**：Codex CLI で `codex login` 済みであること（`%USERPROFILE%\.codex\auth.json` を参照）
- **開発・ビルド時**：Node.js 22+、Rust（`rustc` / `cargo`）

## 使い方（開発・ビルド）

```powershell
# 依存パッケージのインストール
npm install

# 開発モードで起動
npm run tauri dev

# NSIS インストーラー ＋ 単体 .exe をローカルビルド
.\build.ps1

# 単体 .exe のみビルド（インストーラーなし）
npm run build:exe
```

ビルド成果物は `%USERPROFILE%\.cargo-target\ai-quota-widget\release\`（インストーラーは `bundle\nsis\` 配下）に出力されます。

### GitHub Releases での配布

```powershell
.\release.ps1 0.1.0
```

バージョン更新・コミット・`v0.1.0` タグの push を行うと、GitHub Actions（`.github/workflows/release.yml`）が自動で以下をビルドして Releases に公開します：
- `AIQuotaWidget_<version>_x64-setup.exe`（NSIS インストーラー：スタートメニュー登録・アンインストール対応）
- `AIQuotaWidget_<version>_x64.exe`（単体実行ファイル）

### テスト

```powershell
npm run build
npm run test:rust
```

## 注意事項

- 本ツールは各サービスの非公式・内部エンドポイント（Claude OAuth usage API / Antigravity ローカル Language Server RPC）を利用しています。サービス側の仕様変更により動作しなくなる場合があります。
- Claude の OAuth トークンは期限切れ時に `refreshToken` を使って自動更新されます（リフレッシュ自体が失敗した場合のみ、`claude` CLI で再ログインしてください）。
