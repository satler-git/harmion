# App保存要求とローカル状態 v1

この文書はnode/applicationの保存要求・再送要求の形式と、ローカル状態の契約。HTTPのendpointと一般アプリ向けOAuthフローは native App API で実装済み（[App API](../docs/core/app-api.md)）。

## 保存要求

`SaveRequest` はrequest_id・content_id・commandを持つ。IDは32 bytes。Content IDはクライアントが生成し、同IDの別createは拒否する。更新IDと編集時刻はhostが発行し、要求には含めない。

| command | 入力 | 条件 |
|---|---|---|
| Create | 項目→値 | body必須。作成後のWrite Filter |
| Edit | 編集トークン、項目→値 | 固定された通常値グループのみ置き換える |
| Resolve | 解決トークン、項目→値と明示した版ID | トークン取得時の候補の部分集合のみ |
| Delete | トークン | 通常削除はWrite。削除競合の解決は管理権限 |
| Keep | 管理トークン | 全権限の管理ツール、live/deleted混在basis |
| Restore | 管理トークン、復元全体の項目→値 | 全権限の管理ツール、deletedのみのbasis |

Editの省略項目は未変更。Restoreの省略した既知属性は不存在、既知kindはfalse。非公開kind競合の変更・解決は管理ツール限定。本文の通常編集はそれらを暗黙に解決しない。

## 要求のcanonical bytes（HRQ-v1/v2）

保存再送の比較に使う。record-v1の共通整数・文字列・field・value・ID集合の符号化と同じ。上限も1 MiB・深さ64・要素予算32,768を共通で適用する。

1. magic `48 52 51 00`（HRQ＋NUL）、u32 version=1（32バイトトークン）または2（可変長トークン）。
2. request_idとcontent_id、それぞれ32 bytes。
3. u8 command: Create=0、Edit=1、Resolve=2、Delete=3、Keep=4、Restore=5、Select=6、RestoreFrom=7。
4. Create以外は編集/解決/管理トークン。version 1は32 bytes固定、version 2はu32長（1..4096、32は不可）＋bytes。
5. Create/Edit/Restoreはu32個数＋field/value列。Resolveはu32個数＋field/value/replaces列。Delete/Keepは追加データなし。
   Selectはu32個数＋field・選択した版ID・replaces列。RestoreFromは本文文字列＋u32個数＋本文以外のfield・選択した版IDの列。

`Select` はトークンが固定した候補から値を取得する。選んだ版は明示された置換対象にも含める。kind の選択には全権限が必要。`RestoreFrom` は管理トークンで取得した削除済み状態から値を選択する。本文を明示し、既知の属性・kindを省略した場合はRestoreと同じ規則で未設定・非所属にする。

重複・非canonical順序・未知version/tag・末尾bytesは拒否する。version 2で32バイトのトークンまたはCreateを送る形は非canonicalとして拒否する。

生成済み更新ID・時刻・認証credentialを要求比較に混ぜない。request_idはapp_idと組にして保存し、同じappの別要求への使い回しはRequestIdReuseとする。

## 認可・トークン・再送結果

- 認証は各use caseのSQLiteトランザクション内で行い、現在の失効・期限・grantを確認する。認証コンテキストを外部から組み立てる公開APIはない。
- 初回のOS所有者向けbootstrapだけが最初の管理grantを発行する。既存の失効済みappがあっても再bootstrapは不可。通常のgrant発行・変更・失効はManageAppsを検査する。
- OS所有者向けbootstrapのcredentialはhostが生成する32 bytesの不透明秘密。保存するのは用途分離したSHA-256 verifierのみ。Debug表示からcredentialと編集トークンを除外する。通常のアプリ接続はOAuthの短命access tokenと回転するrefresh tokenを使う（[App API §6](../docs/core/app-api.md#6-oauthとローカル構成)）。
- Read/Write FilterはAllまたはKinds（指定kindのいずれかに所属）。全Read/Writeだけでは管理権限にならない。
- 編集トークンはcontent_id・固定basis・用途をDBに保存し、履歴から当時の候補を再構築する。使い捨てにせず、現在basisへ差し替えない。ReadなしのWriteへ別途トークンを渡せるが、トークン自体は権限を与えない。
- 保存前後の通常kindsで現在のWriteを確認する。削除済みContentの古いlive basisからの編集も、保持された現在の項目で認可する。
- 保存成功時は更新、受理ログ、結果用トークン、再送結果を一緒にcommitする。
- native HTTPSでは、閲覧可能な保存時snapshotが応答上限を超える場合も、HTTP 200で元の更新IDと保存完了を返す。この場合は `view: null` と `view_error: "response_too_large"` を返す。
- 再送は元のupdate_idと保存時snapshotを返す。本文は保存時に返せた場合のみ候補とし、さらに現在のReadが保存時と現在のkindsの両方を許可する場合に限る。失効・期限切れなら再送も拒否。Writeのみの元受領結果に、後から本文を付け足さない。
- 一般ReadViewはContent、不透明トークン、公開可能な項目競合、削除競合フラグのみ。内部basisや非公開kind候補は含めない。管理inspectは削除済みContentと復元用トークンを取得できる。

## SQLite schema v2

v1の正本・ログ・Peerカーソルに、apps、app_kinds、edit_tokens、token_basis、request_resultsを追加。既存のnode/log epochは変えない。これらのローカル表はPeer転送の対象外。保存adapterは認可ルールを持たず、nodeのトランザクション内ユースケースが判断する。

ネットワーク境界の認証・OS側credential保護・OAuth・購読失効は native で実装済み。この文書は保存要求の形式とローカル状態の契約を定める。

## 一括保存 HBS v1

`POST /app/v1/save-batch` の要求・応答・競合・再送の契約は [App API の一括保存](../docs/core/app-api.md#一括保存)に従う。[相互運用テスト用の要求](fixtures/save-batch-v1.hex)は request_id が 0x09 の32バイト反復で、0x01 と 0x02 をそれぞれ32回反復した Content ID に本文「A」と「B」を順に作成する。ファイルの16進表記をバイト列に戻したものが HTTP 本文になる。結果の各 update_id と edit_token は16進文字列で返る。
