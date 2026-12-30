# ロードマップ

状態: 計画 / 対象: リポジトリ全体 / 最終更新: 2026-12-30
正となる実装: 各項目の「根拠」列

この文書は「何を作るか」ではなく「何を先に決め、何を先に使い始めるか」を持つ。順序は確定ではない。
番号（`D-` 決定、`S-` スパイク、`W-`/`M-`/`L-`/`C-`/`A-`/`P-`/`T-` 作業）で他文書から参照する。

**Phase という語は使わない。** 現行文書には Mote 製品 Phase 1–5、Mote HUD P0–P5、Android ノード Phase 0–5 の3体系があり、
「Phase 3 を保留」がどれを指すか一意でない。以後はこの文書の ID で参照する。

## 1. 決定済み（2026-11-28〜2026-12-30）

| ID | 論点 | 決定 | 含意 |
|---|---|---|---|
| D-1 | Mote の音声認識 | 自前の ASR を書かない。短文の音声は OS の音声入力（IME）に頼る | `VoiceProbeService` は実験用のまま。認識エンジン抽象化を Mote に作らない |
| D-2 | Mote の録音 | 背景継続・60分連続・元音声の保持は保留（要件からは消さない） | OS 入力は Activity フォーカス必須で、この3点を代替できない。将来の再開候補として残す |
| D-3 | Pebble の音声 | 時計側の dictation を使う。認識は電話側のクラウド（WisprFlow）で行い、Mote は文字を受け取るだけ | Mote に音声入力が無くても Pebble 経路は成立する（§2.1） |
| D-4 | Pebble の経路 | watch → AppMessage → Mote(Android) → 既存の保存経路 | App API が loopback 限定なので watch からノードへ直結しない |
| D-5 | Mote → Wiki の直結 | やらない。整理されていない Mote のデータは Wiki に入れない | 将来 `capture-copy` kind を追加し、整理済みのコピーだけを Wiki へ移す |
| D-6 | Mote データの編集主体 | Wiki 側から Mote のデータを編集しない | 一方向（Mote → Wiki）を保つ。双方向同期を作らない |
| D-7 | Wiki のデイリーノート | 作る。短文ストリームから選別して1本に統合し、Wiki へ入れる | [Folio の要件](apps/folio/requirements.md#3-スコープ) では当初 Could 扱いだった。v1 の範囲を広げる決定 |
| D-8 | Ledger の計算 | 自宅 PC の Interpreter に置かない。hledger ライブラリをビルドして Android アプリにリンクする | [node の要件](apps/node/requirements.md#L555-L565) の「方式未決定」を決めた。計算は Interpreter の有無に依存せず、アプリが常に持つ。最初に通すのは GHC のクロスビルド（S-2） |
| D-9 | Ledger の範囲 | journal の記入・閲覧に加え、グラフ/統計、レシート撮影 OCR、領収書メール取込、予算管理 | 台帳アプリではなく「記録＋取込＋集計」のアプリになる。取込は Agent 基盤（A-1）を共有 |
| D-10 | takusu の接続 | 今はやらない。設計を先に詰める | 理由は原子性（§2.3）。`takusu-contracts::Storage` への差し替えは設計後 |
| D-11 | 出荷/CI | 早期に固める | 実体はほぼ完成している（§2.4）。残りは小さく、アプリ追加の前提 |
| D-12 | 既存ノート | Scrapbox ×2、Obsidian ×2（どれも小規模）。エクスポート後に Agent で整理を回す可能性がある | 取込は「変換」と「整理」の2段に分かれる（W-1 / W-2） |
| D-13 | 取込時の整理 | 整理せず、そのまま入れる。整理は入れた後に本人または LLM が継続して行う | 取込で消さない・選ばない。削除の判断を取込に混ぜない（プライバシーと不可逆性のため） |
| D-14 | frontmatter の行き先 | 本文から属性へ移す。`user` 名前空間に1キー1属性（[core の要件](core/requirements.md#34-属性の名前空間) §3.4） | 本文と属性の二重管理を作らない。条件検索をキー単位で行えるようにする |
| D-15 | 定期ノート | kind を分けず `wiki.template` + `wiki.date`。タイトルは期間の識別子（§3.5） | 日付リンクがそのまま解決する。過去の取込分と生成分を同じ列で扱う |
| D-16 | MCP の優先度 | 整理の手段として選択肢には入るが、優先しない | A-3 は W-3 の後に置く。整理はまず機械的な候補列挙（W-2）で足りる |
| D-17 | 編集面 | GUI にも Android にも領域つきエディタを持つ | Wiki 要件 §16 Q5（GUI 内編集は行わない）を撤回する。Neovim の役割は定義し直す（[composition.md](apps/folio/composition.md)） |
| D-18 | 原子性 | 複数 Content のバッチ受理を入れる。保証はローカルのみ | 全却下を基本にする。§3.2 と §5.3 の「原子的に保存しない」を改訂する |
| D-19 | 埋め込みの保存形 | 保存はマーカーのみ。展開結果は表示形 | 部品を編集してもホストの本文が変わらない＝偽の競合を作らない |
| D-20 | 添付のバイト列 | SQLite の別テーブルに BLOB。レコードログには入れない | バックアップ・移行・GC を通常の Content と同じ道具で扱う（[attachments.md](core/attachments.md)） |
| D-21 | バイト列の転送 | peer の新しいメッセージ。hash を問い合わせて通常同期で未取得の原本を取得 | 全ピアへの一斉 push をしない。チャンク転送と hash 検証 |
| D-22 | 添付の上限 | 1件 10 MiB のみ。合計クォータは設けない | 容量管理は利用者に委ね、参照の無いバイト列だけ GC する |
| D-23 | 添付の回収 | 自動で走らせない。任意のタイミングで実行できる操作として提供する | Wiki などから起動する（[attachments.md](core/attachments.md)） |
| D-24 | Android の原本転送 | 通常同期に従う | 一方から接続した同じラウンドで双方の不足原本を複製する |
| D-25 | 検索の統合 | 1つの契約、実装はノードのみ | ノードは端末の中で動くので、逐次検索もノードで行う。アプリは条件を渡すだけで、端末内の索引を持たない（2026-11-29 改訂）。Folio（Desktop のノード接続・Android）と Mote CLI/HUD/Android は接続済み（[search.md](core/search.md)） |
| D-26 | 添付のサムネイル | クライアントが作り、端末のキャッシュに持つ | ノードに置かない。原本は常に1つ（[attachments.md](core/attachments.md)） |
| D-27 | 添付は画像に限らない | `media_type` は任意。上限は 1件 10 MiB 以内。超えるものは対象外 | PDF は v1 の移行対象外というだけ |
| D-28 | 合成編集の面 | GUI と Android は一枚に近い形で編集。Neovim は別 pane（維持は未定） | 実装は Android を優先する（[composition.md](apps/folio/composition.md)） |
| D-29 | 埋め込みの構文 | `![[...]]` は Wiki 構文として解釈。`!``` ` フェンスは解釈しない（ハイライトのみ）。`!{{ }}` は D-36 で採用（クエリ合成） | 保存は参照だけ。編集時に中身を出す |
| D-30 | 編集は描画しながら行う（Live Preview 方式） | 生テキスト主体の編集画面にしない（[composition.md](apps/folio/composition.md)） |
| D-31 | フェンス参照の補完 | id が存在すれば既存 Content の参照。無ければ（または id 無しなら）保存時に新規作成。編集時は本文を補完して出す | 2つの場合で扱いを分ける（[composition.md](apps/folio/composition.md)） |
| D-32 | 「ソースを開く」を廃止 | 「リンク解除」に一本化。解除時に本文を残すか外すかを確認する | 逃げ道を作らない |
| D-33 | 保存をユーザーに意識させない | 自動保存し、失敗だけ知らせる。まとめて確定は C-8 の後 | §5.3 の「Content 単位で選ばせる」をやめる |
| D-34 | 埋め込みの深さ | 2 まで編集可。3 は読み取り専用で展開、4 以上は「深すぎる」＋ページとして開く | 開いたページでは深さが1つ減る（2026-11-29 改訂） |
| D-35 | 埋め込みの区切りの見せ方 | 角括弧を時計回りに90°回した上下のキャップで囲み、親子を示す。区切りは編集不可。操作は上キャップ | リンク解除などの操作は上に集める（[composition.md](apps/folio/composition.md)） |
| D-36 | デイリーノートの合成記法 | `!{{ query }}` を採用し、当たった Content を ID 順に並べる。Wiki 構文として解釈する | 条件は kind と属性。並び順の指定は未決（[daily-note.md](apps/folio/daily-note.md)） |
| D-37 | テンプレート | 変数と関数を持つ仕組み（zk 相当を目指す）。生成時に置換して新しいページを作る | 表示時に毎回展開しない。記法は合成の `!{{ }}` と衝突しない形にする |
| D-38 | タグ | 属性タグ・タグ画面を持たない。**空のページへのリンクをタグとして扱う**（Scrapbox 式） | リンク元がそのまま「タグ付けされたページ」になる。FR-01/09/21/22 を読み替える |
| D-39 | ナビゲーション | ページ中心。Android は[タブと下部操作](apps/folio/android-navigation-and-editor.md)を採用。左からのドロワー。ホーム（一覧）は持つ | ホームで一覧できる画面は残す。すべてのページはドロワーの奥 |
| D-40 | 2-hop | 件数制限なし。共通リンク数で重み付け | 関連はページ本文の下に、スクロールで見える位置に置く。Android は D-47 でリンクパネルに移した |
| D-41 | テンプレートの用途 | デイリー以外にもテンプレートを作れる。デイリーに使うテンプレートを指定できる | テンプレートはページとして持つ（[daily-note.md](apps/folio/daily-note.md)） |
| D-42 | 競合の解決 UI | 基盤（Android ノード・管理画面）を充実させ、アプリでは作らない | 解決はノードアプリの競合画面で行い、Android の Folio と Mote は「解決」から開く。ノードアプリ側の画面を強化する（C-11）。本文はどれもテキストなので、アプリごとの解決画面は不要（[android-design.md](apps/folio/android-design.md)）。Folio Desktop は検出と下書きレベルの2操作（読み直す／この端末の下書きで上書き）だけを行い、フィールド単位の解決はしない。Linux にはノードアプリの入口が無いため、Desktop からの競合画面への誘導は未実装（[記録](records/2026-12-22-folio-desktop-conflicts.md)） |
| D-43 | オフライン | SDK が共通の購読・オフラインキャッシュ API を提供し、各アプリはそれを使う | ノードが落ちていても読み書きを続ける。読み取りキャッシュは Rust SDK の永続化と Android SDK の保存先・認可主体の受け渡しで実装し、Mote は SDK を使う。未送信操作の永続化は未実装。2026-11-30 改訂 |
| D-44 | 意味検索 | 後回しにする。全文検索を先に完成させ、試作の結果で判断する | C-10 は全文検索のみ（[search.md](core/search.md)） |
| D-45 | OAuth refresh の再送 | 消費済み refresh token は一切再受理しない。再提示されたら token family 全体を即時失効させる。クライアントは消費済み token を自動再送しない | 2026-12-30 に 120 秒の再送猶予を廃止し、厳格単一回転へ変更した（`0c19991`）。当初は HUD の refresh 応答喪失を再試行として救うため 120 秒以内の再送を受理していたが、再利用検出が最大120秒遅れる穴を残すため取り消した。応答を失ったクライアントは再送せず再接続・再認証を選ぶ（[app-api.md](core/app-api.md#6-接続認可とトークン)） |
| D-46 | 再接続後の旧接続 | 新しい credential を保存する前に、旧 client を `revoke-self` で失効させる。管理画面の「接続済み」は app が有効で OAuth family を持つ完了要求だけを出し、それ以外は接続履歴に「失効」として出す | 再接続のたびに使えない接続が管理画面に増えるのを防ぐ。失敗しても新接続は成立し、旧系列は最長30日で消える |
| D-47 | リンクの表示（Android） | 本文末尾のインライン一覧をやめ、直リンクと 2 hop を1本のリンクパネルに統合する。入口は下部ナビの「リンク」と本文末尾の上スワイプ。リンク元/リンク先の区別をなくし、相互は1行。0件はパネルを出さない | D-40 の「本文の下に置く」を Android では置き換える。2 hop の件数制限と重み付けはそのまま（[android-design.md](apps/folio/android-design.md#5-リンクパネルv5)） |
| D-48 | 標準検索 v1 の一致規則 | 空白区切りの複数語は AND。完全な部分一致と文字レベルの typo を長さに応じた上限で許容し、1〜2文字語は部分一致のみ。読み・同音異義に基づく読み替えと意味検索は対象外 | 検索対象は API の `fields` で本文または属性キーを指定し、指定順を優先する。`wiki.title` などの属性を特別扱いしない。`filter` と `Read<Filter>` を候補選択に適用し、アプリは索引を持たない（[search.md](core/search.md)、2026-12-17） |
| D-49 | 参加証明 v1 の証拠ログ上限の残件 | v1 では修正しない。信頼できるノードだけを参加させる運用で避け、改造する場合は v2 で証明の畳み込みと飛ばし ACK を入れる | 非実効記録の予算枯渇でページ拒否が続く、issuer の生涯クォータ、sub-issuer の木で member 予算を埋められる、の 3 点は証拠の圧縮・GC が v1 の範囲外であることに由来する（[membership.md](core/membership.md#制限として残すもの)、[監査記録](records/2026-12-20-code-audit.md)、2026-12-20） |
| D-50 | 監査指摘のうち wiki-desktop 専用のものの扱い | 保留する。Folio Android の安定化を優先し、`apps/wiki-gui`・`apps/wiki-server`・`apps/wiki-lsp` だけに依存する指摘はまとめて後回しにする | 同時に Folio Desktop も安定化させる余力がないため。対象は第2回の AM-1・AM-2・AM-3・AM-7〜AM-9・AM-11 と第1回の AU-08・AU-16・AU-21・AU-22・AU-24・AU-25・wiki 系 UI コピー。`crates/wiki-core` と `crates/folio-ffi` は Folio Android も使うので含めない（[監査記録](records/2026-12-21-code-audit.md)、2026-12-21） |
| D-51 | Desktop の読み書きの形と外部 Neovim の位置づけ | 読み書きは「**開いたら編集状態**」とし、読み面と編集ボタンを持たない。常設のクローム（左サイドバー・常設目次・右インスペクタ・下部ステータスバー）を置かない。外部 Neovim は**任意の副経路**とする | 読み面・編集ボタンを前提にした要件を外す。niri のウィンドウグループ・レイアウトプリセット・双方向フォーカス同期を要件から外す。D-28 の Neovim（別 pane）は任意の副経路として読み替える。W-11 の前提（[design.md](apps/folio/design.md) §4・§5.1） |
| D-52 | Desktop の複数ウィンドウとタブ | **1プロセス複数ウィンドウ**。開き方はブラウザ準拠の3系統（そのまま＝現在のタブ、`Ctrl`/`Cmd`＋クリック＝裏タブ、`Shift`＋クリック＝新しいウィンドウ）。中クリックは X11 のプライマリ選択の貼り付けに任せる（AntiWebUI が中押しで貼り付けるため、既知の逸脱）。タブが1枚のときはタブバー・戻る/進む・`+` を出さず高さだけ予約する。起動時は最後のウィンドウを復元し、`Ctrl+Shift+T` の履歴を永続化する | 画面分割はアプリ内に持たず niri に委ねる。タブ／ウィンドウのライフサイクルは [text-buffer.md](apps/folio/text-buffer.md) §8。W-11・W-12 の前提（[design.md](apps/folio/design.md) §3）。`Shift`＋クリックによる新しいウィンドウ、`Ctrl+Shift+T`、起動時の複数ウィンドウ復元は W-12（マージ 9fd1870）で実装済み。2026-12-23: 0c85941・7690b7f で `Ctrl+Shift+T` の元ウィンドウ復元、NewWindow の heading fragment を追加し、`anti-webui-app` 0.1.0 の vendoring で runner の最初のウィンドウ制約を解消した（任意の順序でウィンドウを閉じられる）。カーソル写像の書記素クラスタ境界対応のため `anti-webui-core` も vendoring した。 |
| D-53 | 本文テキストの正本の置き方 | 本文の正本は **`ContentId` ごとに1つの `DocumentBuffer`**、表示は `ViewState` とする | 保存・Undo・競合の主体を `DocumentBuffer` に一本化し、面ごとのバッファと編集トークンを作らない。D-19・D-42 と整合。W-12 の前提（詳細は [text-buffer.md](apps/folio/text-buffer.md)） |
| D-54 | Desktop の `Ctrl+K` | **1本のリスト**にし、セクション分けをしない。空入力は Frecency 順＋日付のデイリー行（`Ctrl+D`）、作成は完全一致がないときだけ（`Ctrl+Enter`）、設定は「設定」検索時のみ、見出しジャンプは `#` または `Ctrl+Shift+O` | 検索結果の専用画面を作らない。常設目次を置かない（D-51）代わりの移動手段になる。D-39 のホーム／ドロワーとは別。W-11 の完了条件（[design.md](apps/folio/design.md) §7） |
| D-55 | ホームと本文下リンク・2-hop の見せ方 | ホーム（`Ctrl+T` の一時タブ）と本文下のリンク・2-hop 領域は**同じ全幅6列の正方形寄りカードグリッド**を使う。リンクは直リンクとバックリンクをフラットに混在させ、2-hop は1列目をタイトル専用のアンカーカードにする | D-40 の「本文の下に置く」を Desktop で具体化する。右インスペクタや下部シェルフへ分けない。D-47（Android のリンクパネル）とは別の面。W-11 の完了条件（[design.md](apps/folio/design.md) §6・§8） |
| D-56 | 埋め込みの区切りの見せ方（Desktop） | 埋め込みの下端は**1px の閉じ線**（空帯を作らない）。折りたたみは上キャップ左端のトグルに一本化。ラベルは snippet の形式・言語のみ。**深さ上限は警告をやめ、通常のリンクへフォールバック**する | D-34 の「深すぎる＋ページとして開く」を Desktop ではフォールバックに置き換える。D-35 の上下キャップは維持。W-11 の完了条件（[design.md](apps/folio/design.md) §5.3） |
| D-57 | 添付画像と Interpreter の見せ方（Desktop） | 添付画像は本文に**インライン**（幅広はブレイクアウト、クリックで全画面拡大、挿入は `Ctrl+V` とドラッグ＆ドロップ）。Interpreter の結果は埋め込みと同系統の静かな枠とし、**エラーも強調しない** | W-5 の完了条件に反映する。D-20・D-26・C-9 の範囲（原本の持ち方）は変えない（[design.md](apps/folio/design.md) §5.4・§5.5） |
| D-58 | 書式と同名リンク候補の規則 | 書式は**ツールバーを持たず auto-surround**（選択中に `*` `` ` `` `[` を入力すると記号で囲む）。同名リンクの候補はページ名を出さず、**作成が古い順**（同時刻は Content ID 昇順）に並べる | 書式ツールバーを要件から外す。メタ情報を出さないぶん候補の並びが唯一の手がかりになる。W-11 の完了条件（[design.md](apps/folio/design.md) §5.2・§9） |
| D-59 | Desktop の配色とフォント | 配色は **OKLCH ベースの低彩度ダーク**（21トークン、本文と主要 UI は AA 4.5:1 以上）。フォントは本文が IBM Plex Sans JP、コードが Monaspace Argon | 階層は枠線ではなく面の明度差で作る。テーマの一括トークンが無いため視覚言語は部品単位で作る。W-11 の完了条件（[design.md](apps/folio/design.md) §10） |
| D-60 | アクセシビリティと `wiki/workspace` | アクセシビリティ（AT-SPI ブリッジ）は当面対象外。`wiki/workspace`（[要件](apps/folio/requirements.md#16-未決事項) §16 の Q18）は採らない | AT-SPI ブリッジを W-11 の完了条件に含めない。要件 §16 Q18 を不採用として閉じる（[design.md](apps/folio/design.md) §2・§13） |
| D-61 | 管理プレーンの分離 | 管理操作を App API から分離し、所有者専用の管理プレーンへ移す。アプリの grant から `ManageApps` / `ManageNodes` を外し、`admin.secret` を管理経路から外す。互換期間は設けない | 管理ツールは全 grant の AppPrincipal ではなく所有者プリンシパルになる。App API の管理操作と管理アプリ向け grant を削除する（[node-management.md](core/node-management.md) §4） |
| D-62 | 管理とローカル App API のトランスポート | ローカル管理は UDS、ローカル App API は HTTP over UDS、遠隔管理は SSH stdio ブリッジ。ノードは管理用のネットワークリスナーを開かない。ノード実行ユーザーと SSH ログインユーザーを同じにする。Peer の TLS と Cloudflare は別系統 | 管理用 loopback HTTPS、証明書固定、CA、Origin/CORS、ブラウザセッションを削除する。遠隔アプリは SSH の Unix ソケット転送で届ける。Windows は named pipe を後回し（[node-management.md](core/node-management.md) §5） |
| D-63 | 所有者認証と承認 | チャネル認証は OS / SSH、R2 は所有者 SSH 鍵の SSHSIG challenge 署名。管理セッション用の追加認証は今は入れない。Android は Keystore で包んだ seed の SSHSIG で同じ R2 を満たす | ノード実行ユーザーと SSH ログインユーザーを同じにする前提。別ユーザーは将来ソケットのグループ許可と管理セッション署名で対応する（[node-management.md](core/node-management.md) §6） |
| D-64 | 所有者鍵の登録 | 鍵の形式と検証は変えない。初回登録の認可を `admin.secret` から管理チャネルへ移し、追加・失効・回復・enforce は管理プレーンに載せる。Android は in-process の管理プレーンへ移す | offline / host-only の初回登録は維持する。複数 credential を持て、端末ごとに別の鍵でよい（[node-management.md](core/node-management.md) §6） |
| D-65 | 管理 UI | 管理 Web を廃止し、CLI と TUI に一本化する。承認受信箱、ノード、アプリ、所有者、export、Content の閲覧・競合・編集を TUI に載せる。Content の編集は一時ファイルと `$EDITOR` で行う。GUI は入れない | 管理用 loopback HTTPS、ブラウザセッション、起動端末の `y` 確認、パスキー計画（C-5 / S-4）を削除する。通知は外部フック、Android は既存のアプリ内 UI（[node-management.md](core/node-management.md) §7） |
| D-66 | アプリ認可 | ローカルノードのブラウザ OAuth を廃止する。登録・要求・所有者承認・単回 code・access/refresh・期限・失効・監査という OAuth 的な状態機械は維持し、UDS の HTTP で提供する。redirect、PKCE、loopback callback、OAuth origin、HTTPS、CA は外す | MCP サーバーは通常のアプリとして UDS で資格情報を取得する。標準 OAuth が必要になったら HTTP(S) アダプタを後から足す（[node-management.md](core/node-management.md) §8） |
| D-67 | 非対話 R2 | 完全非対話の R2 は当面扱わない。既定を fail-closed の対話のみとし、本番用の `--non-interactive` や `--approval=stdio` は作らない。deploy-rs などの自動化は R2 以外の操作だけを扱う | 1Password / FIDO2 の承認ポップアップは人間の確認として扱う。将来必要なら明示的な opt-in を別途設計する（[node-management.md](core/node-management.md) §10） |
| D-68 | 移行 | 互換期間なしで一斉に切り替える。移行順は管理プレーン、ローカル App API の UDS 化、アプリ認可の UDS 化、管理用 TLS/CA の削除 | 管理 Web、管理用 loopback TLS/CA、セッション、パスキー計画を削除する。所有者認証の SSH assertion、監査、回復、membership、Peer の TLS、Cloudflare は維持する（[node-management.md](core/node-management.md) §11） |

## 2. 現状（事実）

- native / Android ノード / Mote は実使用に入っている。Wiki は定着していない。
- Wiki の実装は資料より進んでいる。Desktop GUI（閲覧と Neovim 編集）、Android Folio（本文のその場編集、デイリー生成、プロパティ、検索）、共有基盤（取り込み、スニペット、provider、ストリーミング）が動く。
  node モードの `save` / `create_page` / `create_snippet` / `convert_fence` / `delete` / `update_meta` は使える
  （[store.rs:900](../apps/wiki-server/src/store.rs#L900)）。
- ノードに本文と文字列属性の検索 API `search` が入った（2026-12-18、契約は [search.md](core/search.md)）。索引は SQLite FTS5 の bigram/unigram 転置索引、検索セッションはプロセスのメモリに持つ。Folio（wiki-server のノード接続・wiki-gui・Android）と Mote CLI/HUD/Android を接続し、アプリ側のローカル全文検索を削除した。Mote Android のライブ検索 UI も実装済み（2026-12-19）。
- Mote Android と HUD に URL のリンク表示と OGP プレビュー、Mote Android に Material 3 のスヌーズ時刻ピッカー、ノードに同期フロンティア API `frontier` / `frontier-wait` が入った（2026-12-19）。
- 実装状況の正本は [docs/apps/folio/status.md](apps/folio/status.md)。
- Desktop の Folio シェル（シェル・視覚言語・編集面）は既定のシェルで、旧シェルは 2026-12-24 に削除した。正本は [design.md](apps/folio/design.md)（決定 D-51〜D-60）で、本文バッファとビューの分離は [text-buffer.md](apps/folio/text-buffer.md)。実装状況は [status.md](apps/folio/status.md) §3。
- 2026-12-30: Interpreter v2 を完了した（B1〜B9b、監査①②）。契約は [interpreter-v2.md](../contracts/interpreter-v2.md)。v1 から capability 委譲・`reads` 検査・パターン認可・`revoked` tombstone・統合接続 v3・単一 WS 多重化へ移行し、`wiki-server` の built-in Provider 3本、Folio、`wiki-lsp`、Mote、Android 管理画面を接続した。
- 2026-12-30: 敵対的監査の修正を完了した。OAuth の厳格単一回転と restore 後の管理プレーン `owner-enroll` 遮断（`0c19991`）、iroh ALPN v2 優先（`bd6330a`）、Worker DO の frame 検証順序と `storage.sync`/outbound のエラー処理（`e549428`・`fbb5fc8`）、Android SDK の single-flight refresh・購読ハンドル解放・WorkManager/KeepAlive（`8bc35ca`）、Folio Desktop の競合リロードと `editor_proof/` 分割（`521654f`・`3b6b312`）を入れた（[記録](records/2026-12-30-interpreter-v2-and-audit-hardening.md)）。

### 2.1 Pebble の音声は電話側で処理される

SDK 4.33.1 の `emery`（Pebble Time 2）に `dictation_session_create/start/stop` がある
（`~/.local/share/pebble-sdk/SDKs/4.33.1/sdk-core/pebble/emery/include/pebble.h:2118-2200`）。

- 認識は**時計では行わない**。`dictation_session_create` は「電話アプリが未接続、または音声 dictation 非対応なら NULL」を返す。
- 失敗理由に `FailureConnectivityError`（BT もインターネットも無い）、`FailureRecognizerError`（クラウド認識失敗）、
  `FailureDisabled`（利用者設定で無効）がある。
- 成功時のコールバックに**転写済みの文字列**が渡る。時計側の UI で確認・採用する。

したがって Pebble 経路は Mote の ASR に依存しない。逆に言えば **OS 音声入力に寄せる決定（D-1）と Pebble の決定（D-3）は同じ決定**で、
どちらも電話の認識器の精度に乗る。未確認なのは「Android の現行 Pebble アプリで dictation が有効か」だけ（S-1）。

クラウド認識器は WisprFlow。電話の OS 入力（IME）とは別の認識器なので、精度と遅延を一律に扱わない。M-1 では電話の IME と時計の dictation を別々に測る。

### 2.2 時計は「画面を出さずに話す」を担当する

OS キーボードの音声入力は Activity のフォーカスが要る。画面消灯中の連続録音はできない（D-2）。
一方 PT2 の dictation は「時計を上げて1発話」を画面ロック中でも成立させる。**保留した要件の一部は時計が引き受ける**。

### 2.3 複数 Content の原子性（takusu の懸念は仕様上の制約）

[core の要件](core/requirements.md#32-保存の契約) の C-8 は同じ受付ノードに送った一括要求を原子的に確定する。別ノードでの同時可視化や別リクエストをまたぐ補償は C-4 で扱う。
D-10 の判断は正しい。影響範囲は限られる。

- 影響する: 1操作で複数 Content を整合させたいもの（takusu のエンティティ群、レシート1枚から journal＋予算＋勘定科目を作る処理）。
- 影響しない: 1 Content だけを書くもの（デイリーノートの生成、Mote の短文）。取込のように「N 件を独立に作る」ものは
  部分成功をレポートすればよい。

解くなら冪等な `request_id` と補償（[app-api.md](core/app-api.md) の保存 receipt が土台）で、仕様変更として扱う（C-4）。

### 2.4 出荷はほぼ完成している

- タグ起動の署名リリースが動く（[release-android.yml](../.github/workflows/release-android.yml)）。
  APK・mapping・証明書 SHA-256・SHA256SUMS を Release へ出す。
- アプリ追加は [release-apps.toml](../android/release-apps.toml) に `[[app]]` を1つ足す形になっている。
- `versionCode` の単調増加は [release-app.sh:89](../android/scripts/release-app.sh#L89) が既に検査する。

残りは「トリガーのタグ列挙が `node-v*`/`mote-v*`/`folio-v*` の直書き」「native の Nix package が古い文書のまま」程度（P-1）。

### 2.5 既存ノートの実測（W-1b の前提）

構造とキーだけを数えた。本文は読んでいない。

| ソース | 種類 | ページ | 行 | frontmatter |
|---|---|---|---|---|
| `~/ws/neozk` | Obsidian | 229 | 3,327 | 88 |
| `~/ws/zk` | Obsidian | 729 | 11,651 | 443 |
| `~/ws/satler_*.json` | Scrapbox export | 21 | — | — |
| `~/ws/satler-p_*.json` | Scrapbox export | 72 | — | — |
| 合計 | | **1,051** | 約15,000 | **531** |

- 記法は Wiki とほぼ一致する（`[[x]]`・`[[x|y]]`・`![[x]]`・見出し・箇条書き・フェンス）。
- 定期ノート（daily/weekly/monthly/yearly）が **329ページ（全体の34%）**。`zk` は `Daily/YYYY-MM-DD`、`neozk` は `Periodic/YYYY/Mnn/Wnn/` の階層を持つ。
- 日付リンクは大半が既存ページに解決する。未解決の日付リンクは 17本だけで、日付以外の未解決が 173本（存在しないか改名済みのページ）。
- frontmatter の主なキー: `author` `title` `isbn` `publisher` `category` `status` `url` `published` `finished` `id` `aliases` `tags` `lat`/`lng` と、`kanban-plugin` などのプラグイン設定。

## 3. ゲート

機能の完成ではなく、実使用で区切る。

| ゲート | 意味 | 現状 |
|---|---|---|
| G1 | 毎日 Mote で記録し、週1回 Wiki で整理している | Mote は達成、Wiki が未達（Folio の実装は進んでいる） |
| G2 | スマホから Wiki に書ける（時計・デイリーノート経由でよい） | 実装済み（Android Folio。日常使用は未確認） |
| G3 | 外部エージェントが grant 経由でデータを読める | 未着手 |
| G4 | 2つ目のアプリが同じ基盤で動く（Ledger） | 方式決定済み、実装前 |

## 4. 作業項目

サイズ: S ≤3日 / M 1–2週 / L 3週以上。

### 4.1 Wiki（G1 の本体）

| ID | 項目 | サイズ | 前提 | 完了条件・根拠 |
|---|---|---|---|---|
| W-0 | 属性の名前空間と定期ノートの契約を決める | S | — | 完了（[core の要件](core/requirements.md#34-属性の名前空間) §3.4・§3.5）。`user` 名前空間と `wiki.template` / `wiki.date` |
| W-1a | `import` を node バックエンドへ配線 | S | — | node モードで 501 を返さない（[store.rs:825](../apps/wiki-server/src/store.rs#L825) の許可リスト）。部分失敗をレポートし、再実行で重複しない |
| W-1b | 取込: Obsidian 2 vault（958ページ）と Scrapbox 2 プロジェクト（93ページ） | M | W-0, W-1a | 完了（2026-12-07）。[`apps/notes-import`](../apps/notes-import) の一回限りCLIで、停止した `main` へ1030ページ・106画像を取り込んだ。W-1a は使っていない。リンクは一意なものをID化、frontmatter→`user.*`、定期ノートは `wiki.period` / `wiki.date`、`.trash` / `Templates` / `tpl` を除外し、画像も含めた。重複タイトルと未解決リンクは W-2（[記録](records/2026-12-07-notes-import.md)） |
| W-2 | 取込後の整理（リンク修復・重複統合・タグ付与） | M | A-1, D-13 | 取込はそのまま入れ、整理は継続的に行う。まず機械的な候補列挙から |
| W-3 | デイリーノート | M | D-7, D-15, U-1 | テンプレートからの生成と「今日のデイリー」は Android で実装済み。短文ストリーム（Mote）から選別して1本にまとめる部分が残る（M-4）。`wiki.period=daily` と `wiki.date` を書き、テンプレートを使った場合は `wiki.template` に Content ID を入れる |
| W-4 | 鮮度: 起動時スナップショットをやめ、ノードの Subscribe に繋ぐ | S–M | — | 実装済み（2026-12-25）。server の subscribe/resume・有界変更ログ・node 購読ポンプ、GUI の購読 worker・snapshot の一括公開・changes 適用・cursor の接続先/条件スコープ・reset_required・watch/明示 refresh フォールバック。Android は SDK の購読を使う |
| W-5 | 添付画像・SVG の埋め込み表示 | S | — | 実装済み。Android は本文中の添付画像を表示する。Desktop は画像を本文に**インライン**で置き、幅広は中央カラムから左右へ広げ（ブレイクアウト）、クリックで**全画面拡大**、挿入は **`Ctrl+V`・ドラッグ＆ドロップ**（`Ctrl+V` は 2026-12-26 にクリップボード画像へ対応）、**ファイル名はホバー時のみ**画像内に控えめに出す（[design.md](apps/folio/design.md) §5.4）。2026-12-30 時点の残制限は、生 `image/*` MIME のドロップ（`text/uri-list` のファイルパスのみ）・SVG の `width`/`height` 未対応・node backend の添付が `image/*` のみで `attachment_gc` が原本を削除しないこと。ホーム/リンクのカードは `Summary.thumbnail` があれば実画像を高さ128px・`contain` で表示する（未取得時のみプレースホルダ） |
| W-6 | 競合: 3-way マージ、アプリからの kind/delete 競合解決 | M | — | 複数端末で書く前に必要。それまでは後回し |
| W-9 | 合成編集: 領域つきエディタで複数 Content を1枚として編集する（GUI と Android） | L | D-17, D-19, D-28 | Android の文書エディタと取り込み先のその場編集（深さ2、本文・タイトル・プロパティ・表）は実装済み。残りはフラグメント、競合時の取り込み UI（[composition.md](apps/folio/composition.md)）。**Desktop のインライン編集は W-11 で実装する**（この項目では追わない。二重管理にしない）。Neovim は別 pane |
| W-10 | snippet 変換の1回保存化 | S | C-8 | `!` フェンス変換が今は2回の保存（[status.md](apps/folio/status.md#2-共有基盤)）。バッチ受理に寄せる |
| W-11 | Desktop の作り直し（シェル・視覚言語・編集面） | L | D-51〜D-59 | [design.md](apps/folio/design.md) の骨格・体験・視覚言語が実装され、モック（[mockups/folio-desktop](../mockups/folio-desktop)）と一致する。本文の Live Preview 編集・表のセル編集・埋め込みのその場編集・auto-surround が動く（根拠: [design.md](apps/folio/design.md)）。2026-12-22: 新シェルで骨格・体験・視覚言語を実装済み（残りは W-4 と Elyx 比較のデザイン差分）。2026-12-23: モック更新（86cfa48）とモック監査の P0/P1 修正（df9a5fe・71ae80c・e4f56b2。タブバー 42px/タブ 36px、Material Symbols Outlined のアイコン、インスペクタの `user.*` read-only とフッター、ホーム/リンクの中央寄せグリッドとサムネイルのプレースホルダ、表・コード・タスク・入れ子リストの調整）を入れた（[記録](records/2026-12-23-folio-desktop-mock-audit.md)）。2026-12-23（実UIフィードバック）: カード4辺18pxパディングとオーバーフロー時のみの下端フェード、画像帯88→48px、カード間16px/由来境界32px、下120px、表の外枠と縦罫線、ブロック角丸10pxと下端ボーダー統合、インデントガイドの親マーカー基準（eceacb3。モック未追随）を入れた（[記録](records/2026-12-23-folio-desktop-ui-feedback.md)）。残りは W-4（Subscribe）と Elyx 比較で残ったデザイン差分（`Ctrl+E` ヒント、未作成リンクの破線、埋め込み解除の2択確認ダイアログ）。2-hop の子の行間重複は P2 として残置。2026-12-24（実UIフィードバック第2弾）: 埋め込みの折りたたみ4隅角丸、フォーカス時キャップ背景 `accent-quiet` のみ（枠・Esc・チェック廃止）、深さ3の折りたたみ、`⋯` を「ページで開く」「リンク解除」の2項目に統一。タブ矢印のコントラスト改善。パレットの区切り線・面のみの選択・見出し `#` アイコンと `H1`/`H2` 表示。カレンダーの「今日」テキストボタン・5/6週可変・ドット余白。同名リンク選択の枠なし面選択、削除キャンセルの面ボタン、ライトボックスの濃スクリムと閉じる位置。インスペクタのテキストのみ日時・素のプロパティ行・`PageInfo.created_at`/`updated_at` による分精度統一を入れた（[記録](records/2026-12-24-folio-desktop-ui-feedback-2.md)）。残りは `user.*` 編集、実画像表示、ガイドのタブ/スペース混在近似。2026-12-24（第3弾）: Lucide アイコン移行、カレンダー復帰ボタンの今月非表示/別月 `LocateFixed`、pending 添付 Option B（48px行）、未解決の非 Interpreter 埋め込み Option C（キャップなし36px行）、pending→画像のスクロールアンカー補正、シェブロン背景を開閉で統一（[記録](records/2026-12-24-folio-desktop-lucide-embeds.md)）。ネスト埋め込みは右端フル幅の C/D を Elyx で再検討中。2026-12-24（第4弾）: タブの閉じるボタンを右端固定（短いタイトルでも余白が偏らない）。カレンダーのドット仕様を確認・文書化。ネスト埋め込みは背景なし＋左 `[` ブラケットの Variant 1/2 を Elyx 下書きに再作成（未実装）。詳細は [記録](records/2026-12-24-folio-tab-close-and-nested-variants.md)。2026-12-24: `Ctrl+K` に検索時のみの「ホーム」コマンド（`Ctrl+T` ヒント、一時ホームを開く）を追加。ネスト埋め込み Variant 1 改（字下げなし・背景なし・左ブラケット）とカレンダーの「今日」インジケータ案を Elyx 下書きで検討中。詳細は [記録](records/2026-12-24-folio-palette-home-and-calendar-mocks.md)。2026-12-26（実機フィードバック）: `Ctrl+Shift+N`/`Ctrl+Alt+N` のウィンドウ操作、`Ctrl+V` の画像貼り付け、本文画像の最大高 180〜400px、メニューの外側クリック・`Esc`・スクロール・別操作での閉鎖、ホームカードの実サムネイルと `Summary.updated_at` ソート、複数行抜粋160文字、`Ctrl+F` の移動と選択スクロール追従を入れた。2026-12-30: 競合リロードで同一 revision でもサーバ内容が保存済みと異なれば install する修正（`521654f`）と `editor_proof/` のモジュール分割（`3b6b312`）を入れた。残りは 2-hop 子の行間重複（P2）・`user.*` 編集・ガイドのタブ/スペース混在近似（埋め込み解除の2択確認ダイアログは将来の検討、`Ctrl+E` ヒントは表示しない）。正本は [design.md](apps/folio/design.md) |
| W-12 | Desktop の複数ウィンドウと本文バッファ | M | W-11, D-53 | `ContentId` ごとの `DocumentBuffer` と `ViewState` が分離され、同じページを複数の面で開いても自己競合しない。カーソル写像・Undo の帰属・未変換フェンスの遷移が [text-buffer.md](apps/folio/text-buffer.md) のとおり（根拠: [text-buffer.md](apps/folio/text-buffer.md)）。2026-12-22: `FolioCore`/`FolioState` と `DocumentBuffer`/`BufferView` の分離、複数ウィンドウ、`Ctrl+Shift+T` の閉じたタブ履歴、起動時の複数ウィンドウ復元、到達可能性によるバッファ解放、削除の全ウィンドウ波及を実装（マージ 9fd1870・コミット a09ac70）。2026-12-23: 0c85941・7690b7f で残制限の一部を修正し、既存テストを新仕様に合わせて bb5ab7a で更新した。`anti-webui-app` 0.1.0 を `third_party/anti-webui-app` に vendoring し（workspace の `[patch."https://github.com/bea4dev/AntiWebUI"]`）、最初のウィンドウを閉じると残りも閉じる runner の制約を解消して任意の順序でウィンドウを閉じられるようにした（2ウィンドウ probe を Wayland/niri で実機確認）。`Ctrl+Shift+T` は元のウィンドウへタブを戻してフォーカスし、元が無ければ同じ `window_id` で再作成する。`Shift`＋クリック（NewWindow）でも heading fragment を適用する。カーソル写像は書記素クラスタ境界へ丸める（`anti-webui-core` の vendoring）。W-12 の残りは共有 Undo/Redo のみ（anti-webui の Undo 履歴が `EditorRef` 単位で、未編集の別ウィンドウの `Ctrl+Z` が他ウィンドウの編集を戻す）。未変換フェンスの遷移（W-10/C-8）は範囲外 |
| W-13 | built-in Provider `wiki/links` | M | — | 完了（2026-12-30）。読み取り専用の `crates/wiki-core` のリンク索引から直リンク・バックリンク・2-hop を1回で返す built-in Provider `wiki/links` を実装し、`wiki/backlinks` を置換した。`include`（`outgoing`/`backlinks`/`two_hop`）と `limit`（1〜200、省略時50）を受け付け、上限超過は `partial: true`、並び順は時刻非依存の決定論的ソート。全3種（`wiki/links`/`wiki/outline`/`wiki/transclude`）は manifest schema で入力を厳格検証する。計算は読み取り専用の純粋関数で、Content のスナップショットを押し込まない。登録元は `wiki-server`、`reads` は `["wiki"]`。Folio GUI は `![provider(args)]` の汎用引数パーサで構文不正を RPC 前に `invalid_input` として表示し、旧 `provider_call` はパース済み `input` 全体を透過する。Harmion MCP サーバーのツール定義から同じ manifest を利用できるようにする（[interpreter-v2.md](../contracts/interpreter-v2.md)、[status.md](apps/folio/status.md#2-共有基盤)、[記録](records/2026-12-30-wiki-links-provider.md)）。 |

### 4.2 Mote（G1・G2 の入力側）

| ID | 項目 | サイズ | 前提 | 完了条件・根拠 |
|---|---|---|---|---|
| M-1 | OS 音声入力で日常運用を1週間試し、不足を記録する | S | D-1 | 不足が要件（背景・長時間・元音声）に戻るなら D-2 を見直す |
| M-2 | 整形（LLM）と派生 Content | M | A-1, U-4 | 旧 Mote の整形ステップ（roadmap の ID に置き換え済み）。`derived_from` の定義が前提（[mote-design.md](apps/mote/design.md) で未定義） |
| M-3 | 検索 | S | C-10 | 完了（2026-12-19）。標準検索に接続する（[Mote の検索](apps/mote/search.md)）。端末内に索引を持たない。Mote CLI/HUD と Android の検索 UI を実装した |
| M-4 | デイリーノートへ追記する経路の実装 | M | U-1 | Mote Android・HUD の「Wiki へ」と、Folio Android の collection・ID リンクを実装済み。[設計と受け入れ条件](apps/mote/design.md) |
| M-5 | Pebble 連携: AppMessage 受信サービス、UUID 登録、短文 capture 生成、outbox 再利用 | M | S-1 | 切断・再送・認可エラー表示まで。watch に認可情報を置かない |
| M-6 | Capture のスヌーズと期限での Inbox 復帰 | M | — | Android・HUD で実装済み（通知を含む）。CLI は Snoozed 表示なし。[Mote 要件](apps/mote/requirements.md) |
| M-7 | Mote Android の操作の反応 | M | — | 完了（2026-12-20）。タップ時の投影、送信のローカル先行確定と送信待ちの行列、未接続での送信、検索の先頭ページ先行表示を実装した。[記録](records/2026-12-20-mote-android-responsiveness.md)・[設計](apps/mote/design.md#送信待ちの行列) |

### 4.3 Ledger（G4）

| ID | 項目 | サイズ | 前提 | 完了条件・根拠 |
|---|---|---|---|---|
| L-1 | **hledger-lib を aarch64-linux-android へビルドし、JNI から呼ぶ** | L | S-2 | FFI 境界は「journal の文字列 → レポート JSON」に限定し、hledger の型を境界へ出さない |
| L-2 | Android アプリ本体（Compose）: journal の記入・閲覧・残高・register | L | L-1 | データは Content（kind=ledger）の本文。端末の DB を正本にしない |
| L-3 | グラフ・統計・予算 | M | L-1 | hledger の report を使い、描画だけアプリ側 |
| L-4 | レシート撮影 → OCR → 候補 → 承認 → journal 追記 | M | A-2 | D-9。単一 Content への追記で原子性の制約を受けない |
| L-5 | 領収書メールの自動取込 | M | A-2 | 取得経路（IMAP / Gmail API）と権限の設計が別途必要 |
| L-6 | Wiki の ledger 表現との整合 | S | — | Wiki は `!` フェンス → snippet → `ledger/balance` の設計を持つ（[Folio の要件](apps/folio/requirements.md#54-埋め込みブロックとスニペット)）。**同じ Content 形式**にすること。計算はアプリが持ち、Interpreter の有無に依存させない |

### 4.4 認可・admin

| ID | 項目 | サイズ | 前提 | 完了条件・根拠 |
|---|---|---|---|---|
| C-1 | 管理画面の5画面化と承認受信箱 | M | U-5 | 廃止（管理 Web を廃止し、C-13 の TUI へ移す。設計は [node-management.md](core/node-management.md)） |
| C-2 | 監査の表示とエクスポート | S | — | CLI/TUI の監査表示は実装済み（`owner status` と TUI 所有者画面、直近32件表示と全チェーン検証 `audit_valid`）。外部エクスポートのみ未実装（[owner-auth.md](core/owner-auth.md#46-監査)） |
| C-3 | `admin.secret` の二段階ローテーション | S | — | 廃止。`admin.secret` と bootstrap admin app は削除し、管理は管理プレーン、データは通常アプリの接続フローを使う |
| C-4 | 複数 Content の原子性・補償の設計 | M | — | §2.3。takusu（T-1）とレシート取込（L-4）の前提 |
| C-5 | パスキー（WebAuthn） | M | S-4 | 廃止（管理 Web を廃止し、管理 UI を CLI/TUI にするため不要） |
| C-6 | ノードの表示名 | S | — | Node ID の代わりに出す名前をノードごとに持つ。管理 UI・同期状態・membership 一覧で使う。まずローカル保存で始め、他ノードへ同期するかは決めない。無くても動くが、ノードが3台を超えると識別が効く |
| C-7 | Write の前状態検査 | S | — | 実装は更新後の kind だけを検査する（[application.rs:629](../crates/node/src/application.rs#L629)）。仕様の「変更は変更前後」に合わせ、前状態が Filter 外の Content を後状態で当てにいく経路を塞ぐ |
| C-8 | 複数 Content のバッチ受理（原子性） | L | D-18 | [実装契約と受け入れ条件](core/app-api.md#一括保存)。**全却下**（1件でも競合・権限違反なら何も書かない）。保証はローカル原子性のみ。protocol / node / store / SDK / 仕様 §3.2 と §5.3 の改訂を含む。W-10 の前提。受付ノードの HTTPS API・SQLite での原子保存は実装済み。Rust・Android SDK、Mote の Wiki 転送（HUD・Android）、Folio Android の親本文と埋め込み先の保存に接続済み。Desktop の snippet 変換は W-10。server の `save_batch` と GUI の保存 worker は 2026-12-25 に接続済み |
| C-9 | 添付（画像の CAS） | L | — | 既存画像 127件・約45 MB を取り込み、Folio Android の本文中で表示する。各 Content の原本は任意で 1 個。Content は参照、バイト列は SQLite の BLOB。PDF は対象外（[attachments.md](core/attachments.md)） |
| C-10 | 標準検索 API | L | — | ノードに `search` を1つ足す（D-25・D-48）。契約は [search.md](core/search.md)（2026-12-17）。ノードの `search` API・SQLite FTS5 n-gram 属性キー付き索引・Unicode ケースフォールド・OSA typo・メモリ上の検索セッション・Rust/Android SDK は実装済み（2026-12-18）。Folio（wiki-server のノード接続・wiki-gui・Android、テンプレート選択を含む）と Mote CLI/HUD/Android を接続し、アプリ側のローカル全文検索を削除した |
| C-11 | ノードアプリの競合解決画面を強化 | M | — | 実装済み（2026-12-11）。フィールドごとの候補選択・差分表示・解決後の再取得。Android の Folio と Mote から開ける exported の入口（Intent）を付けた（D-42）。Linux にはノードアプリの入口が無く、Folio Desktop から開く導線は未実装（[記録](records/2026-12-22-folio-desktop-conflicts.md)） |
| C-12 | 管理プレーンの分離と UDS/SSH 管理チャネル | M | — | 所有者プリンシパル、管理操作の App API からの移動、`ManageApps` / `ManageNodes` の削除、UDS リスナーと peer credential、SSH stdio ブリッジ、CLI の切替（D-61・D-62・D-63） |
| C-13 | CLI/TUI 管理クライアント | M | C-12 | 承認受信箱、ノード、アプリ、所有者、export、Content の閲覧・検索・inspect・競合・編集。Content 編集は一時ファイルと `$EDITOR`（D-65） |
| C-14 | ローカル App API の UDS 化 | M | C-12 | HTTP over UDS で既存ルート・JSON・エラー・WebSocket を再利用する。SDK にトランスポート抽象を置き、ローカルアプリを切り替える（D-62） |
| C-15 | アプリ認可の UDS 化とブラウザ OAuth 廃止 | M | C-14 | 要求・承認・単回 code・token 交換を UDS に移し、OAuth origin、loopback callback、PKCE、CA を削除する（D-66） |
| C-16 | Android の管理プレーン切替 | S | C-12 | in-process 管理プレーンの呼び出し、`OwnerAdmin` の移行、初回登録の認可変更。Keystore の seed と SSHSIG は維持する（D-64） |
| C-17 | 管理 Web とローカル TLS/CA の削除 | S | C-13, C-14, C-15 | 管理 Web アプリ、管理用 loopback HTTPS、セッション、起動リンク、パスキー計画を削除する（D-68） |

### 4.5 Agent・LLM 基盤（G3）

| ID | 項目 | サイズ | 前提 | 完了条件・根拠 |
|---|---|---|---|---|
| A-1 | LLM バックエンドの抽象化 | M | — | Mote の整形（M-2）、取込の整理（W-2）、Ledger の取込（L-4/L-5）が共有する。**アプリごとに作らない** |
| A-2 | 非構造 → 構造の取込パイプライン（レシート・メール・スクショ） | M | A-1 | 抽出 → 候補 → 承認 → 保存。承認 UI は C-1 の受信箱と共通化 |
| A-3 | MCP（読み取り） | M | W-13（Interpreter v2 実装済み） | Harmion MCP サーバーを実装し、W-13 に続いて優先着手する。通常の App API クライアントとして grant を受け、`interpreter-list`/`watch`/`call` を MCP のツール定義へ反映する。廃止済み C-1 には依存しない。管理権限は与えない（[architecture.md](core/architecture.md#8-interpreterとクライアントの分担)）。権限境界・トランスポート・ツール契約・カタログ同期の正本は [design.md](apps/mcp/design.md)。既定の書き込み grant は `kind=agent` のみとし、`agent` を持たない既存のユーザー資産への変更・削除・後付け `agent` 化はノードの `Write<Filter>`（作成は After、編集は Before/After、削除は Before）が 403 で拒否する。アプリ側で `wiki` 固定や削除禁止は課さない。2026-12-30 時点でサーバー本体と E2E は完了済み: Step 1（設計正本・クレート骨格・`auth`/`connect`/`catalog`/`naming`・CLI 契約）、Step 2a（標準6ツール・動的 Interpreter ツール実行・`_meta`/エラー写像・`read_only`/編集トークン扱い・キャンセル）、Step 2b（Streamable HTTP `/mcp`、Bearer トークン既定必須と自動生成、`--allow-unauthenticated` の loopback 限定、`Origin` 検証、ボディ上限、セッションと SSE の `notifications/tools/list_changed`、切断・`notifications/cancelled`・`DELETE` によるキャンセル、`serve` のグレースフル停止）を実装し、一時ローカル Harmion ノードを使った実 E2E（`agent` kind 境界・Interpreter 露出と SSE・キャンセル・`--read-only`）を含むテストを追加した（[記録](records/2026-12-30-harmion-mcp-server.md)）。残りは配布整備（Nix パッケージ・systemd user service・`harmion-update` への追加） |
| A-4 | MCP（書き込み・承認付き） | M | A-3, C-2（監査表示済み） | Harmion MCP サーバーの書き込みツールを R2 相当の承認（管理プレーンの challenge と所有者署名）を通して実行する。`agent` kind 外のユーザー資産への書き込み経路として A-3 から分離する。廃止済み C-1 には依存しない |
| A-5 | Android 版 Interpreter 基盤 | M | ユースケース確定待ち（保留） | 保留。Android の Provider 常駐・実行方式と利用ユースケースが確定するまで着手しない。確定後は `client-ffi` の Provider 登録・呼び出し、`android/sdk` の API、`android/folio` の埋め込み表示を接続する。ユースケース未確定の間は実装済みとして扱わない |

### 4.6 その他

| ID | 項目 | サイズ | 前提 | 完了条件・根拠 |
|---|---|---|---|---|
| P-1 | 出荷: トリガーを `release-apps.toml` から導出、native package の文書更新 | S | — | アプリを増やす前の整備（§2.4） |
| P-2 | ドキュメント再編（索引・ディレクトリ・状態ヘッダ） | S | — | 完了（2026-11-30）: 索引・状態ヘッダ・Folio の実装状況を整理した（[docs/README.md](README.md)） |
| P-3 | Android ノードの健全性・自動復旧と CI のテスト範囲 | S | — | 完了（2026-12-01）: 起動失敗の再試行、状態監視による再起動、手動再試行、バックグラウンド同期の再試行を追加した。CI は `:app` / `:sdk` / `:mote` / `:folio` の unit test と lint、Worker の構文検査を実行する（[記録](records/2026-12-01-android-node-health.md)） |
| T-1 | takusu の接続設計 | L | C-4 | D-10。`Storage` trait への差し替えは原子性の設計後（takusu リポジトリの `crates/takusu-contracts`） |

## 5. スパイク（順序より先に潰す）

| ID | 問い | 判定にかかる時間 | 外れた場合 |
|---|---|---|---|
| S-1 | Android の現行 Pebble アプリで dictation が有効か（`FailureDisabled` にならないか） | 実機30分 | M-5 を保留し、時計は表示専用へ |
| S-2 | hledger-lib が aarch64-linux-android でビルド・リンクできるか | 半日 | 落ちた場合だけ D-8 を再検討する（Wasm 実行環境か独自実装）。通る前提で L-1 を書いてよい |
| S-3 | 4ソースのエクスポートを見て変換の対応表を作る | 済（構造・件数・キーは測った。対応表は `apps/notes-import` で実装し、未解決リンクの一覧もレポートに残した） | W-1b の形式決定 |
| S-4 | 認可: SSH assertion で完成させるか、`https://localhost` へ移してパスキーを採るか | 不要 | 管理 Web を廃止し、管理 UI を CLI/TUI にするため対象外（D-65・D-68） |
| S-5 | Haas-ja の量子化モデルがスマホで実用的な速度・精度で動くか | 1–2日 | 保留のまま（D-1 は影響を受けない） |

## 6. 推奨順序（提案）

2026-12-30 の更新。Interpreter v2（B1〜B9b・監査①②）と敵対的監査修正を `main` に合流し、W-13 `wiki/links` を完了した（built-in Provider を `wiki/links`/`wiki/outline`/`wiki/transclude` に統一、全3種の厳格入力検証、`include`/`limit`/`partial` と時刻非依存ソート、Folio GUI の汎用引数パーサ）。Harmion MCP サーバーは A-3 の Step 1〜2b を実装し、サーバー本体・標準6ツール・動的 Interpreter 露出・SSE 通知・キャンセル・実ノード E2E まで完了した（[記録](records/2026-12-30-harmion-mcp-server.md)、[design.md](apps/mcp/design.md)）。残りは A-3 の配布整備（Nix・systemd・`harmion-update`）と A-4 の承認付き書き込み経路である。Android 版 Interpreter 基盤（A-5）はユースケースが確定するまで保留する（[記録](records/2026-12-30-interpreter-v2-and-audit-hardening.md)、[記録](records/2026-12-30-wiki-links-provider.md)）。

2026-12-25 の更新。Folio のデータ層 Step 0〜4 を実装した（コミット 3b77b97・5ba418f・f6428b2 と Step 4）。server の `save_batch` 原子契約と `sequence`、GUI の WritePlan/保存 worker・結果不明の同一 `request_id` 再送、server の `subscribe`/`resume`・有界変更ログ・node 購読ポンプ、GUI の購読 worker・snapshot 確定・`changes` の UI 適用・カーソル/ basis のスコープ分離・`reset_required` 再購読・`watch`/明示 refresh フォールバックを入れた。W-4 は完了。残りは W-10 の `!` フェンス1回保存化、旧 `save`/`watch` 削除、状態ポップオーバー、Neovim/LSP の購読移行。

2026-12-23 の更新。Folio Desktop のモックを更新し（86cfa48）、レイアウト・トークン・カレンダー・インスペクタをモックに寄せ（df9a5fe・71ae80c）、4ラウンドの監査で P0/P1 を修正した（e4f56b2）。タブバー 42px（上 2px 余白）・タブ 36px/13px SemiBold・最小100/最大180、非アクティブ `×` はホバー時のみ、戻る/進む/`+` は 36×36px。アイコンを Material Symbols Outlined の SVG に差し替えた。スクリムを `folio_theme` の `SCRIM` / `SCRIM_SOFT` / `SCRIM_FAINT` / `SCRIM_POPOVER` に定数化し、ホーム/リンクのカードグリッドを中央寄せにした。表・コード・埋め込み・Interpreter のブレイクアウトを廃止して本文 800px 内に収め、幅広画像のみブレイクアウトを維持した。カレンダーの選択日/今日の色をモックに合わせた。インスペクタは workspace の `PageInfo.attributes` を追加して `user.*` のみ read-only 表示し、更新/作成はアイコン付きフッター、削除は右下、語数/タグ/別名/種類の行は削除した。`Summary.thumbnail`（最初の attachment 埋め込み）を server の `list` / `workspace` に追加し、ホーム/リンクのカードでプレースホルダスロットを出す（実画像は未実装）。SemiBold フォント（`IBMPlexSansJP-SemiBold.otf`）を `WIKI_SANS_SEMIBOLD_FONT` として同梱・登録した。タスク間隔 10px、入れ子リストの固定インデント 33px/レベル、表のヘッダのみ `surface-raised`、コードの `fn`/`hledger::parse` 色、コピー常時表示、パレットのタイトル優先ソートも入れた。`harmion-wiki-gui` は 338 passed / 1 skipped。server は別作業の未コミット変更でコンパイルできず未実行（前回 90、今回のサーバ側変更は model / store / transclude の thumbnail と workspace の attributes のみ）。P2 の 2-hop 子重複は残置し、W-11 の残りは W-4 と Elyx 残差分（`Ctrl+E` ヒント、未作成リンクの破線、埋め込み解除の2択確認）、W-12 の残りは共有 Undo/Redo のみ（[記録](records/2026-12-23-folio-desktop-mock-audit.md)）。同日の実UIフィードバックによる磨き込み（eceacb3、モック未追随）も入れた（[記録](records/2026-12-23-folio-desktop-ui-feedback.md)）。カードは4辺18px paddingとオーバーフロー時のみの下端フェード・画像帯88→48px、ホーム/リンクは同一グループ内16px・由来境界32px・下120px、表は外枠と縦罫線、コード・埋め込み・表・Interpreter・未解決埋め込みは角丸10pxと本文コンテナ下端の1pxボーダー統合、インデントガイド x は親マーカーの5pxドット中心（`anchor/2*33+9`）に揃えた。`harmion-wiki-gui` は 340 passed / 1 skipped。server は別作業の未コミット変更でコンパイルできず未実行（前回 90、今回のサーバ側変更は `model::excerpt()` のハードカット廃止のみ）。残りは W-4、Elyx 残差分、P2 の 2-hop 子重複、`user.*` 編集、実画像、インスペクタの read-only 面/日時粒度、ガイドのタブ/スペース混在近似（design.md §12 のモック未追随差分も参照）。

2026-12-22 の更新。Desktop 作り直しの土台を入れた（当時は旧シェルが既定、2026-12-24 に Folio を既定化して旧シェルを削除）。`flake.nix` の devShell に wayland を足してネイティブ Wayland での起動を確認し（7d0ab36）、`text_editor` の `LineLook` による wiki 記法の decorate と表セル編集の実証（`--line-look-proof`）、`WikiSource` 境界、新シェル（現在の Folio シェル。常設クロームなし、800px 本文、44px の上端予約、タブとタブごとの履歴、`ContentId` ごとの `DocumentBuffer`、800ms 自動保存と再試行、終了時の flush、21 トークンのテーマ、auto-surround、コードブロックのクローム、埋め込みの表示（7db13af）、本文リンクの遷移、タイトル編集（1da7cef））を入れた。続けてホーム（`Ctrl+T` の一時タブと6列カード、c7d4b9d）、本文下のリンク・2-hop 領域（c7d4b9d）、サーバ `list` の `outgoing_count`/`backlinks_count`、コマンドパレット（`Ctrl+K`）・日付オーバーレイ・カレンダー・`Ctrl+D` の今日のデイリー（86c57ab）を入れた。さらに深さ1–2の埋め込みのその場編集（参照先 `DocumentBuffer` への直接バインド、タブとの共有、深さ3は読み取り専用、深さ4以上はリンク、a8cde4a）と、フォントを IBM Plex Sans JP / Monaspace Argon へ切り替え（f38eca5）を入れた。同名リンク選択の「今後もこのページを開く」による `[[id:<hex>|<label>]]` 正規化（フラグメント保持・空ラベル対応・1回の undo・埋め込み先エディタ対応）と、`Ctrl+I` の読み取り専用メタ情報・プロパティのモーダル（`user.*` は RPC 未露出のため省略）を e2c85f1（マージ dc384fb）で入れた。Interpreter（`![provider(args)]`）の表示と再実行（静かな枠、再実行と「参照をコピー」、エラー／未接続の静かな1行、partial の「一部」、深さ4の非クリック、`WikiSource::provider_call`）を 99c54a4（マージ、実装 541114b）で入れた。デイリーは属性を書けないため ISO タイトルの暫定で、設定コマンドは「設定」ページを開く暫定。さらに IME preedit 中の再装飾・シェルショートカット抑止と、表・コード・埋め込み・Interpreter のブレイクアウト、`Ctrl+I` からの削除確認ダイアログを fd61565（マージ 43f77f2）で、添付画像のインライン表示・ライトボックス・ドロップ挿入と wiki-server の `attributes` / `attachment_put` / `attachment_get` / CAS を a415cc5（マージ 85b3e20）で入れた。Elyx モックとの全体比較を行い、デザイン寄せ（同名リンク選択ダイアログ、本文タイポグラフィ、snippet 埋め込みの行番号付き表示、埋め込みフォーカスとメニューの「編集」・「参照をコピー」削除、幅広画像のブレイクアウト、日付オーバーレイの開閉色、表セル・リンク色、inspector 幅 520px、削除アクションの文言）を 8abbd21（マージ 00e86a3）で入れた（[記録](records/2026-12-22-folio-desktop-elyx-comparison.md)）。続けて、箇条書きガター・折りたたみ・タスクリスト・インデントガイド（`wiki-core` の `list_controls.rs` へ Android から移植、Desktop のガター/チェックボックス/fold/実線・破線ガイド、タブごとの ViewState）を b2c20c9（マージ 313cfbf）で入れた（[記録](records/2026-12-22-folio-desktop-list-controls.md)）。続けて、埋め込みの上キャップ `⋯` に「リンク解除」を追加した（マージ 8b9bc31、実装 22c01de）。解除は Android と同じ単純解除で、ページ埋め込みは `!` を外してリンクに戻し、それ以外は行を削除する（1回の undo、ホストの dirty と自動保存、ネストは編集対象バッファ、`wiki-core` の `embed_removal_range`）。要件 §5.3 は単純解除の現決定に合わせて更新し、2択確認ダイアログは将来の検討にした（独立 Content の作成・本文参照置換の意味論が未決）で、フラグメント付き・深さ3・深さ4以上のリンクフォールバック・読み取り専用プレビュー内のネスト埋め込み・未解決 Interpreter・未接続/エラーは解除不可（[記録](records/2026-12-22-folio-desktop-unlink.md)）。統合レビューで見つかった不具合を a7c646a（マージ 24562a8）と 6d7444f（マージ e4b79fe）で修正した（[記録](records/2026-12-22-folio-desktop-integrated-review.md)）。Export/Import の添付属性・原本、`LinkResolver` への統一、CAS の lock 外化と検証・`attachment_gc`、node backend の属性保持、folio-ffi の `ListControl` 公開（Android の Kotlin 変更はビルド未検証）、GUI の Undo/fold/refresh/IME 保留/タイトル/添付キャッシュ/埋め込み出現キー/#fragment スクロール/ハイライト修正を入れた。`nix develop --command cargo nextest run -p harmion-wiki-gui --locked` は gui 308 passed / 1 skipped、`-p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked` は 222 passed / 0 skipped。W-11 の残りは W-4（Subscribe）、および Elyx 比較で残ったデザイン差分（フォーカス時の `Ctrl+E` キーヒント、未作成リンクの破線下線）。箇条書きガター等の残制限は、折り返し行は最初の視覚行のみ、PageUp/PageDown は隠れ行をスキップしない、Code/Table/Embed を子に含む項目は fold 不可、埋め込み内は fold なし、ヒットエリア 16/18px、省略記号は非編集ウィジェット。Android は `folio-ffi` の `ListControl` を共有するよう移行したがビルド未検証。添付は W-5 として Desktop も対応済み（制限付き。幅広画像のブレイクアウトは実装済み）。続けて、W-12 の複数ウィンドウと本文バッファを a09ac70（マージ 9fd1870）で入れた（[記録](records/2026-12-22-folio-desktop-w12.md)）。プロセス共有の `FolioCore` とウィンドウごとの `FolioState`、`DocumentBuffer` と `BufferView` の分離、`Shift`＋クリックの新ウィンドウ、全ウィンドウ共有の `Ctrl+Shift+T` 閉じたタブ履歴（上限50件・永続化）、起動時の複数ウィンドウ復元、全ウィンドウのタブからの到達可能性によるバッファ解放、ウィンドウ close の flush と session 保存、削除の全ウィンドウ波及を実装した。`nix develop --command cargo nextest run -p harmion-wiki-gui --locked` は gui 327 passed / 1 skipped、`-p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked` は 222 passed / 0 skipped。2026-12-23: 0c85941・7690b7f で残制限の一部を修正し、既存テストを新仕様に合わせて bb5ab7a で更新した。`anti-webui-app` 0.1.0 の vendoring で runner の最初のウィンドウ制約を解消（2ウィンドウ probe を Wayland/niri で実機確認）、`Ctrl+Shift+T` は元のウィンドウへタブを戻してフォーカスし元が無ければ同じ `window_id` で再作成、`Shift`＋クリック（NewWindow）でも heading fragment を適用。カーソル写像の書記素クラスタ境界対応のため `anti-webui-core` を vendoring した。W-12 の残りは共有 Undo/Redo（anti-webui の Undo 履歴が `EditorRef` 単位で、未編集の別ウィンドウの `Ctrl+Z` が他ウィンドウの編集を戻す）。未変換フェンスの遷移（W-10/C-8）は範囲外。

2026-12-21 の更新。Desktop の作り直しを設計した（Elyx のモック [mockups/folio-desktop](../mockups/folio-desktop) と [design.md](apps/folio/design.md)、決定 D-51〜D-60。本文バッファは [text-buffer.md](apps/folio/text-buffer.md)）。次の着手は **W-11 の前提になる実証**（`text_editor` の `LineLook` で wiki 記法の decorate と表のセル編集を動かす）と、**環境の修正**（[flake.nix](../flake.nix) の `LD_LIBRARY_PATH` に wayland を足す。現状は X11 にフォールバックしておりネイティブ Wayland が起動しない）である。実装は W-11 → W-12 の順に進める。

2026-12-20 の更新。「Mote の反応が悪い」というフィードバックを受け、Mote Android の操作経路を調べて M-7 として直した。変更系はタップ時に一覧へ投影し、短文送信は入力欄から端末の行列へ移した時点で確定して未送信の行を出し、未接続でも送れるようにした。検索は先頭ページを先に出す。実機での体感計測は未実施で、数値の受け入れ基準は未設定のまま残る。

2026-12-19 の更新。Mote Android のライブ検索 UI（M-3）、URL プレビュー（Android・HUD）、Material 3 のスヌーズ時刻ピッカー、同期フロンティア API を実装した。Android と HUD の主な機能は揃い、残る大きな項目は Desktop のインライン編集（W-9）、snippet 変換の1回保存化（W-10）、Desktop の購読追従（W-4）、Live Preview 系の残り（W-5）、3-way マージ（W-6）である。

2026-12-18 の更新。ノードの Search API、FTS5 の bigram/unigram 転置索引、Unicode ケースフォールド、メモリ上の検索セッション、Rust SDK を実装した。監査で見つかったバックアップ除外・最終ページ再試行・索引破損時の全再構築・旧 trigram 索引の削除・ページ生成の作業量上限も反映した。10,000ページ・本文約49MiBの合成データで検索 p50 6.5〜115.0ms、索引再構築2.80秒、DB 210.5MiB を計測した（[search.md](core/search.md#性能計測2026-12-18)）。同日、Folio（wiki-server のノード接続・wiki-gui・Android、テンプレート選択を含む）と Mote CLI/HUD を標準 Search API に接続し、アプリ側のローカル全文検索を削除した。Mote Android の検索 UI はその後 M-3 として実装した。

2026-12-17 の着手判断。検索の契約を確定し（D-48）、**C-10 の実装（ノードの Search API と Rust SDK）を先に進める**。Mote の検索（M-3）は C-10 の後に接続する。

2026-11-30 の着手判断。直近の実装は **W-1a → W-1b の本文・属性・リンク → G1 の実使用確認** を推す。node の import が部分失敗を報告し、再実行で重複しないことを小さな入力で確認してから、既存4ソースを取り込む。画像は C-9 後に追加する。W-3 のデイリー生成と D-43 の読み取りキャッシュは利用できる。週1回 Folio で整理する際にどこで困るかを見て、次を選ぶ。

- Mote の短文の集約は M-4・W-3（U-1 は解決済み）。検索範囲が足りなければ C-10 → M-3。
- 複数 Content の保存が課題なら、C-4・C-8 で競合時の受理規則を揃え、C-8 → W-10。画像は C-9 の原本保存を W-1b の移行につなぎ、C-8 の一括保存を使う Folio の貼付と W-5 の表示をつなぐ。
- D-43 の未送信操作は通信断で投稿に困った時点で再評価する。P-1・C-6 と短い S-1・S-2・S-4 は Wiki の取込と独立に進められる。S-3 と P-2 は完了済み。

半年〜1年の見通しでは、Mote で拾った情報を Folio でリンクし、後から再利用できる日常の流れを最優先にする。Android の選択テキスト取り込み（ACTION_PROCESS_TEXT）は実装があるため、G1 では実際に取り込んだ短文を翌週に見つけて整理できるかを試す。次のアプリ候補は Ledger（S-2 → L-1 → L-2）。WASM Runner は Harmion に任意で接続する独立した実行基盤の構想とし、分散実行やリポジトリ分割は別途検討する。

以下は全体の期間感を示す当初案。着手時は上記の現状と各項目の前提を優先する。

| Stage | 内容 | 期間感 |
|---|---|---|
| 1 | P-1（出荷の整備）、C-6（ノードの表示名）、S-1・S-2・S-3・S-4 | 1週間 |
| 2 | W-1a → W-1b → W-3（Wiki の定着＝G1）、M-1（OS 入力の実測） | 2–3週間 |
| 3 | L-1 → L-2（S-2 が通った場合）、C-1 → C-2、A-1 | 3–4週間 |
| 4 | W-2、M-2、A-2、L-4 | 3–4週間 |
| 5 | A-3、M-5（S-1 が通った場合）、C-3・C-4 | 3–4週間 |
| 6 | T-1、L-5・L-6、W-6 | 以降 |

順序が変わる条件:

- S-2 が落ちた場合、L-1 が Stage 3 から外れ、代わりに M-2 と A-1 が前倒しになる。
- S-1 が落ちた場合、M-5 が消え、Stage 5 が縮む。
- G1 に2週間で届かない場合、Wiki の残りを止めて不足を要件に戻す（機能追加を先行しない）。

## 7. 未決と解決済みの論点

| ID | 論点 |
|---|---|
| U-1 | 解決済み。Mote は `capture-copy` の Write で `wiki`・`capture-copy` を持つ集約を作成し、Folio が `wiki.daily-ext-date` で合成する。デイリー本文への直接の書き込みは不要。[表示契約](apps/folio/daily-note.md) |
| U-2 | 取込時の Agent 整理の粒度（全文整形 / リンク修復 / 重複統合 / タグ付与のどれまで） |
| U-3 | `capture-copy` kind の形（D-5 の将来分）。M-4 の手動選択・保存契約は決定済み。他用途で誰が・いつ整理済みと判定するか |
| U-4 | Mote の整形結果を Content として持つか、本文の書き換えにするか（`derived_from` の設計） |
| U-5 | 解決済み。管理 Web を廃止し、SSH assertion を管理プレーンで継続する（D-61・D-65） |
