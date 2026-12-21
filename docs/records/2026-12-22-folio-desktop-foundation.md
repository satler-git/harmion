# Folio Desktop 作り直しの土台（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[flake.nix](../../flake.nix)

## 1. 何をしたか

2026-12-21 の設計（[design.md](../apps/folio/design.md)）を受けて、W-11 の土台を入れた。旧シェルが既定のまま残り、新シェルと実証はフラグの背後にある。

- **環境**: `flake.nix` の devShell の `LD_LIBRARY_PATH` に `pkgs.wayland` を足した（コミット 7d0ab36）。ネイティブ Wayland での起動を確認した。
- **編集面の実証**: `apps/wiki-gui/src/editor_proof.rs`。`text_editor` の `LineLook` で `wiki-core` の文書・インライン解析から wiki 記法を decorate し、表をセル編集できるブロックとして出す。`--line-look-proof` で単独に起動でき、`--snapshot` で PNG を出せる。
- **データ境界**: `apps/wiki-gui/src/source.rs`。`WikiSource` trait と `LocalSource` を置き、wire 型・RPC・キャッシュ・セッションを `main.rs` / `runtime.rs` から移した。
- **テーマ**: `apps/wiki-gui/src/folio_theme.rs`。design.md §10.1 の 21 カラートークンと `Theme` の対応を持つ。新シェルにだけ適用する。
- **新シェル**: `apps/wiki-gui/src/folio.rs`。`--folio-shell` で起動する。
  - 常設クロームなし。本文は最大 800px の中央カラム、上端 44px をタブ用に予約する。タブが1枚のときはタブバー・`+`・戻る/進むを出さず、上端にポインタが乗ったときだけ戻る/進むを出す。
  - 複数タブ、タブごとの戻る/進む履歴、タブの切り替えと終了。スナップショットではなく、保存済みセッションがあれば復元する。
  - `ContentId` ごとの `DocumentBuffer`（本文・エディタ・版・保存状態）と、文書ごとに分離したエディタと undo。非アクティブのタブはエディタをマウントしたまま `display: none` で隠す。
  - `WikiSource` 経由の読込・検索・保存。800ms のデバウンス自動保存、失敗時の dirty 維持とバックオフ再試行、切り替え・タブ終了をまたいだ dirty / `save_error` の保持。ウィンドウ終了時は `on_close_request` で dirty な文書を保存し、失敗したら閉じない。
  - 保存の再試行は RPC をやり直すため、通信断のあとも再接続して保存できる。読み込みに失敗した文書は、そのタブへ戻る操作と一覧の更新（refresh）で再試行する。
  - タブ切り替え（キーボード／クリック）と新規ページ作成（`Ctrl+N`・`+`）では、行のマウント後にアクティブな文書のエディタへフォーカスを移す。隠れているエディタはキーボードフォーカスを持たない。
  - 短い日本語のエラー文言（詳細は stderr）。接続状態は右上の点（通常 `hairline-strong`、失敗時は赤）。文書の保存・一覧更新・新規作成でエラー表示を分ける。
  - 本文は `text_editor` の `LineLook` で wiki 記法を decorate する。表のセルは Enter とフォーカス喪失で確定し、セル範囲を検証して表内の `|` と末尾の `\` を escape する。再構築後はフォーカスを戻すが、カーソル位置は 0 に戻る（既知の制限）。確定していないセルの下書きはタブ終了・ウィンドウ終了で破棄される（既知の制限）。

## 2. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: 38 passed、1 skipped。
- `cargo clippy` と `cargo fmt --check` はクリーン。
- ネイティブ Wayland での起動を確認した。
- 旧シェルが既定で、旧シェルのテストとスナップショットも通る。
- 土台はこの記録と同じコミットで入れた。

## 3. 残り・既知の制限

次の作業は残る W-11 の面である。

- UI スレッドの同期 RPC は既存の挙動のまま。worker は無い。
- W-12 の複数ウィンドウと `DocumentBuffer` / `ViewState` の共有は未実装。現在の `DocumentBuffer` はプロセス／ウィンドウ内で `ContentId` ごとにローカル、新シェルは単一ウィンドウ。
- 保存の再試行は同じ `rev` のまま。競合の検出と解決 UI は無い。
- auto-surround、埋め込みのその場編集、コードブロックのクローム、添付画像、Interpreter、ホーム、`Ctrl+K`、本文下のリンク・2-hop、日付オーバーレイ、ダイアログは未実装。
- 本文のリンクはクリックしても移動しない。タイトル編集（FR-09）は無い。
- D-52 の複数ウィンドウと閉じたタブの履歴は無い。
- フォントは Noto Sans JP / JetBrains Mono のまま。IBM Plex Sans JP / Monaspace Argon ではない。視覚の寸法は一部しか設計に合わせていない。

## 4. 参照

- 設計（正本）: [design.md](../apps/folio/design.md)
- 本文バッファ: [text-buffer.md](../apps/folio/text-buffer.md)
- 実装状況: [status.md](../apps/folio/status.md) §3
- 計画と決定: [roadmap.md](../roadmap.md)
