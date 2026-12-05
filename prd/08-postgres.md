# 08. Postgres への移行

本章は、DB を MySQL 8.4 から **Postgres 18** へ移す設計を定める。
**状態**（2026-12-06）: **本番を Postgres に切り替えた**（§7.4）。リポジトリの中の後片付けも済ませた（§8.3 の 5）。残りは本番の側の後片付け（切り替えの 1 週間後）。

所有者の別のプロジェクト（seseraki・girls-side-analysis）で、同じ構成（drizzle-orm 1.0 rc・node-postgres・Postgres 18）への移行を済ませている。
とくに girls-side-analysis は、このリポジトリと同じく「main にマージすると数分で本番に出る」形での切り替えまで行った。
その設計と記録（同リポジトリの `prd/10-postgres.md`）を下敷きにし、videmus の形に合わない所だけを変える。

---

## 1. 目的とスコープ

### 目的

- **配信 ID とチャンネルの相互参照を DB の側で守る**（[03](./03-data-model.md) §2・§2.3）。
  Postgres の deferred constraint で、`current_channel_id` を not null の外部キーにできる。
  これで「`current_channel_id` が null」「存在しないチャンネルを指す」（G4）を DB が弾く
- 所有者の Postgres に寄せ、**MySQL を運用から外す**
- 途中で失敗したマイグレーションが半分だけ当たる状態を無くす（MySQL の DDL は 1 文ごとに暗黙のコミット。Postgres は DDL もトランザクションに入る）
- 本番 DB へのスキーマの適用手順（[02](./02-architecture.md) §3 の「要確認」）を、マイグレーションのファイルと適用のエントリで決める

### 方針

- 🔒 **挙動を変えない差し替えに徹する。** 例外は §4 の相互参照の制約と、それに伴う §5.1 の変更だけ。
  どちらも [03](./03-data-model.md) が「あるべき姿」としている振る舞いで、本番データが満たすことを dry-run で確かめてから入れる（§6.4）
- 🔒 **MySQL には一切書かない。** 切り替えに失敗したら、前のイメージに戻すだけで元どおり動く（§7.3）

### スコープ外

- 配信者のログイン（Better Auth の表。[06](./06-auth-and-trust.md) §4）。Postgres に移した後で、別に足す
- G5（チャンネルの上限を API が検査しない）・G8（チャンネルの削除で視聴用 URL が失効しない）。DB の型と制約では直らない

## 2. 構成

| 項目 | 内容 |
|---|---|
| 版 | **Postgres 18**（dev・CI・本番とも同じ。公式イメージ） |
| 本番の配置 | 所有者の VPS の Postgres のインスタンス（seseraki・highscore-must-fall と同じもの）に**同居する**。専用の DATABASE `videmus` と専用のロールを作る（2026-12-06 に所有者が決定）。具体は公開リポジトリに書かない |
| ドライバ | **node-postgres（`pg`）** + `drizzle-orm/node-postgres` |
| ロール | **管理ロール**（DDL。マイグレーションとデータ移行だけが使う）と **server ロール**（DML のみ。常駐の resource-server）の 2 つ |
| locale | DATABASE を **`C.UTF-8`（builtin のロケールプロバイダ）**で作る。並べ替えはコードポイント順（JS の文字列比較と同じ） |

### 2.1 同居の作法

girls-side-analysis の §2.1 と同じ。

- ロール名はインスタンス全体で共有されるので、接頭辞を付けてほかのプロジェクトのロールと分ける（例: `videmus_admin` / `videmus_server`。具体は所有者が決める）
- 🔒 **`REVOKE CONNECT ON DATABASE … FROM PUBLIC`** を流し、自分のロールにだけ `CONNECT` を付ける（ほかのプロジェクトのロールから繋がらないように）
- DATABASE とロールの用意は**冪等な TS のエントリ `provision`**（superuser で流す。`--check` で現状を表示するだけ）にし、dev・テスト・本番で同じコードを通す
- server ロールには表を作る権限を渡さない。管理ロールが作る表への DML 権限は **default privileges** で先に宣言する
- **接続数**: プールの上限を小さく明示する（node-postgres の既定は 10）。**既定 5、`PG_POOL_MAX` で変えられる**

### 2.2 環境変数

🔒 **MySQL の頃の変数（`DB_HOST` / `MYSQL_*`）と名前を衝突させない。** 切り替えの前に本番の env へ**両方を並べて置ける**ようにするため（§7）。
並べておけば、自動のデプロイで新しいイメージが入っても、自動の切り戻しで古いイメージに戻っても、どちらも自分の変数を読んで動く。

| 変数 | 用途 |
|---|---|
| `PG_HOST` / `PG_PORT` / `PG_DATABASE` | 接続先（port 既定 5432） |
| `PG_USER` / `PG_PASSWORD` | server ロール（常駐の resource-server） |
| `PG_POOL_MAX` | server のプールの上限（既定 5） |
| `PG_ADMIN_USER` / `PG_ADMIN_PASSWORD` | 管理ロール（マイグレーション・データ移行。**常駐の resource-server の env には置かない**） |
| `PG_SUPERUSER` / `PG_SUPERUSER_PASSWORD` | `provision` だけが使う |
| `MYSQL_*` / `DB_HOST` | データ移行の読み取り元（§6。移行が済んだら外す） |

- libpq の標準の `PGHOST` などは使わない。node-postgres と psql が**暗黙に読む**ので、設定し忘れても別の値で繋がってしまう

## 3. 型と名前の対応

### 3.1 表名は小文字の snake_case にする

Postgres は引用符の無い名前を小文字に畳むので、PascalCase の表は psql で毎回 `"BroadcastIds"` と引用符が要る。
列名はすでに snake_case。**TS 側の名前（`broadcastIds`・`channels`）は変えない。**

| 今 | 移行後 |
|---|---|
| `BroadcastIds` | `broadcast_ids` |
| `Channels` | `channels` |

### 3.2 型

| 列 | MySQL（今） | Postgres |
|---|---|---|
| `broadcast_ids.id` / `channels.broadcast_id` | `varchar(36)` | 同じ |
| `broadcast_ids.current_channel_id` / `channels.id` | `varchar(21)` | 同じ（`current_channel_id` は **not null**。§4） |
| `broadcast_ids.is_available` | `boolean`（`tinyint(1)`） | `boolean` |
| `channels.name` / `channels.description` | `varchar(256)` / `varchar(1024)` | 同じ（既定値も同じ） |
| `channels.created_time` | `timestamp`（秒まで） | **`timestamptz`**（既定の精度。接続の時刻帯に依存しない） |

- `created_time` は秒より細かくなる。同じ秒に作ったチャンネルの並び（[03](./03-data-model.md) §1.2 の作成順）が定まるようになるだけで、ほかに影響は無い
- 自動採番の列は無い（配信 ID は UUID v4、チャンネル ID は nanoid をアプリで振る）
- MySQL の照合順序（大文字小文字を区別しない）に頼っているクエリは無い。ID の比較はどれも完全一致で、ID は大文字小文字を区別して作っている（nanoid）。
  ⚠ MySQL では大文字小文字だけが違う ID が同じ行に当たっていた。Postgres では当たらなくなる（正しい ID で来る限り差は出ない）

## 4. 相互参照の制約

[03](./03-data-model.md) §2.3 の計画を実装する。

- `broadcast_ids.current_channel_id` を **not null** にする
- `(id, current_channel_id)` → `channels (broadcast_id, id)` の**複合の外部キー**にする。現在のチャンネルが**自分のチャンネル**であることまで DB が守る
  （今は `updateBroadcastsChannelsCurrent` がアプリで確かめている）。参照先に `channels (broadcast_id, id)` の UNIQUE が要る
- **`DEFERRABLE INITIALLY DEFERRED`**・`ON DELETE NO ACTION`。検査はコミットのときなので、配信 ID とチャンネルを同じトランザクションで入れられる
  - `ON DELETE RESTRICT` にはしない（RESTRICT は遅延できない）
  - 配信 ID ごと消すとき（`broadcast_ids` の行を消すと `channels` が cascade で消える）は、参照する側の行も消えるので違反にならない
- ⚠ drizzle は外部キーの `DEFERRABLE` を書けない。この制約は**手で書いたマイグレーション**（`drizzle-kit generate --custom`）で足し、schema には書かない（コメントで示す）。
  そのため dev でも **`drizzle-kit push` を使わない**（DB を schema に合わせようとして、この制約を消す）。マイグレーションのファイルを当てる（§8.1）

### 4.1 これで変わる振る舞い（§1 の方針の例外）

| 場面 | 今（MySQL） | 移行後 |
|---|---|---|
| 選択中のチャンネルを削除する（G4） | 削除できる。`current_channel_id` が消えたチャンネルを指したまま残る | **DB が弾く。** API は **409** を返す（§5.1） |
| `current_channel_id` が null の配信 ID を読む | `getBroadcastsById` が補う（最も古いチャンネルにする・無ければ既定のチャンネルを作る） | null になりえないので、補う処理を消す |

- G4 は §4 で閉じる。[07](./07-roadmap.md) §2 から外すのは移行本体の PR
- 管理ページは、選択中のチャンネルに削除ボタンを出さない（#92。移行の前に入れる。§9）。409 は、UI を経ずに API を呼んだときと、
  別のタブで選択を変えたあとの古い画面から押したときにだけ返る

## 5. コードの変更点（移行本体）

| 箇所 | 変更 |
|---|---|
| `database/db/schema.ts` | `pg-core` へ移植。表名（§3.1）・型（§3.2）・not null と UNIQUE（§4）。遅延の外部キーはコメントで示す |
| `database/db/index.ts` | node-postgres の `Pool`（上限を明示。§2.1）。接続は `PG_*`（§2.2）。アイドルの接続のエラーで落ちないようにリスナーを付ける |
| `database/db/lib.ts` | §5.1 |
| `database/drizzle/` | 0000（drizzle-kit が schema から作る）と、遅延の外部キーを足す手書きの 1 本（§4） |
| `database/` のエントリ | `provision`・`migrate`・`addTestData`（seed） |
| `resource-server/src/server.ts` | 停止のときに閉じるプール（`Pool.end()` は Promise を返すので今と同じ形） |
| `resource-server` の本番イメージ | `provision.js`・`migrate.js`・マイグレーションのファイルを同梱する（使い捨てコンテナで流す） |
| `docker-compose.yml` / CI | Postgres 18。CI で実 DB のテストを回す（§8.2） |

### 5.1 `lib.ts`

- `createBroadcast`: 配信 ID とチャンネルを 1 トランザクションで入れる。`current_channel_id` を最初から入れる（null で入れて後から更新する手順は要らない）
- `getBroadcastsById`: `current_channel_id` を補う処理を消す（§4.1）。読むだけになる
- `deleteBroadcastsChannels`: 選択中のチャンネルを消そうとしたら、DB の外部キーの違反（SQLSTATE 23503。遅延なのでコミットで出る）を
  **409** として返す。どの行の違反かは、エラーの制約名で見分ける
- 同時に走ったときの振る舞い: 今の書き込みはどれも 1 行か、同じ配信 ID の中で完結する。
  Postgres の既定の分離レベル（READ COMMITTED）で、gap lock を前提にした箇所は無い（girls-side-analysis のような DELETE + INSERT は無い）。直列化のロックは足さない

## 6. データ移行

girls-side-analysis の §6 と同じ方式。表が 2 つしかないので、そのぶん小さく作る。

### 6.1 方式

- 🔒 **自前の TS スクリプトを本番イメージに同梱するエントリ**（`migrate-from-mysql.js`）にする。VPS の上で MySQL から読み、Postgres へ書く。
  そのイメージだけ MySQL のドライバを一時的に持つ（§8 の後片付けで外す）
- 🔒 **MySQL には書かない。** 読み取りは `START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY`（2 表を同じ時点で読む）
- 接続: Postgres は**管理ロール**、MySQL は `MYSQL_*`
- 移行先が「**遅延の外部キーがある（マイグレーションが当たっている）・2 表とも空**」でなければ**何もせずに中止する**（二重実行・取り違えの防止）

### 6.2 変換

- `created_time`: 🔴 **時刻帯を、MySQL のセッションとドライバの解釈の両方で UTC に固定する。** どちらか片方だけだと、もう片方の時刻帯の分だけ全行がずれる。
  - **セッション**: 最初の SELECT より前に `time_zone = '+00:00'` にする。MySQL の `TIMESTAMP` は内部では UTC で持ち、接続のセッションの時刻帯で文字列にして返す。
    固定したあとに `@@session.time_zone` を読み返し、UTC でなければ何も書かずに中止する
    （seseraki が「外すと全行が 9 時間ずれる」と記録した罠。dev の MySQL のコンテナは `TZ=Asia/Tokyo`）
  - **ドライバ**: mysql2 は、文字列を JS の `Date` にするときに接続オプション `timezone`（既定は Node のプロセスの時刻帯）で解釈する。
    `dateStrings: true` で文字列のまま受け、UTC として明示的に解釈する（Node の `TZ` に左右されない。girls-side-analysis と同じ）
- `is_available`: `tinyint(1)` → `boolean`
- 🔒 **全体を 1 つのトランザクションで入れる。** 途中で失敗したら Postgres は空のまま

### 6.3 相互参照の直し（§4 を満たさない行）

本番には、§4 を満たさない配信 ID がありうる（G4 で選択中のチャンネルを消したもの・`current_channel_id` が null のもの）。
移行のときに、**今の `getBroadcastsById` が null のときに使う規則**で直す:

- `current_channel_id` が null、または自分のチャンネルを指していない → **最も古いチャンネル**にする
- チャンネルが 1 つも無い → 既定のチャンネル（名前 `チャンネル名`・説明は空）を作って、それにする

⚠ 消したチャンネルを指していた配信 ID は、**視聴用 URL が変わる**（今は消したチャンネルの ID がそのまま視聴用 ID になっている。[03](./03-data-model.md) §2.1）。
dry-run で件数を出し、所有者が知ったうえで流す。

### 6.4 検査（既定 dry-run）

- **既定は dry-run**: 同じトランザクションで全部入れてみて、遅延の制約も含めて検査し（`SET CONSTRAINTS ALL IMMEDIATE`）、最後に ROLLBACK する。`MIGRATE_APPLY=1` で COMMIT
- 書き込みの後（COMMIT の前）に**表ごとの件数を MySQL と照合する**（§6.3 で作ったチャンネルの数を足して比べる）。違反か不一致があれば apply でも ROLLBACK して非 0 で終わる
- 🔒 **出力に配信 ID を出さない**（配信者の身分証。[06](./06-auth-and-trust.md)）。§6.3 で直した行も、違反の行も、件数と（あれば）チャンネル ID だけを出す
- 練習は手元で行う（§6.5）。本番のデータでも、切り替えの前に dry-run を流す（§7.1）

### 6.5 実装と練習（2026-12-05）

- 実装（⚠ 切り替えのあとの後片付けで外した。中身は #91 と git の履歴にある）: エントリは `database/migrate-from-mysql.ts`（本番イメージでは `migrate-from-mysql.js`）。本体は `database/mysql-migration/`
  （`convert.ts` 値の変換と §6.3 の直し・`mysql-source.ts` 読み取り・`write.ts` 書き込みと検査と照合）
- 違反の扱いは girls-side-analysis より小さくした: 違反の行を 1 行ずつ列挙せず、最初の違反の表・SQLSTATE・制約名を出して ROLLBACK する。
  表が 2 つで、§6.3 の直しのあとに残りうる違反がほぼ無い（MySQL の外部キーと型がそのまま移る）ため
- テスト: `convert.test.ts`（変換。Node の `TZ=Asia/Tokyo` で UTC として解釈すること・§6.3 の規則）と `write.test.ts`（実 Postgres。行を注入し、dry-run・apply・二重実行の中止・違反・件数の不一致）
- ✅ 練習（使い捨ての MySQL 8.4（`TZ=Asia/Tokyo`）に、MySQL の頃の DDL で 2 表を作り、練習用の行を入れた → 使い捨ての Postgres 18）:
  - 行: 正常 2 件・`current_channel_id` が null 2 件（うちチャンネル無し 1 件）・消したチャンネルを指す 1 件、チャンネル 6 行
  - dry-run・apply とも違反 0 件・件数一致（§6.3 で作ったチャンネルを含めて 7 行）。2 回目は「空ではない」で何も書かずに止まった
  - `created_time` が MySQL の `UNIX_TIMESTAMP` と秒まで一致した（Node も `TZ=Asia/Tokyo` で動かした。9 時間のずれが無い）
  - 本番イメージに同梱した `provision.js` → `migrate.js` → `migrate-from-mysql.js` の順でも同じ結果になった
  - dev の MySQL はデータを tmpfs に置いていて（起動のたびに消える）、移す価値のあるデータを持たないので、練習の読み取り元にはしなかった

## 7. 切り替え

⚠ **このリポジトリは main にマージすると resource-server が数分で本番に出る**（[02](./02-architecture.md) §3.1）。
**移行本体の PR のマージがそのまま本番の切り替えになる。** 移行本体とデータ移行エントリは、**どちらも切り替えまでマージしない**。
データ移行は **PR の枝のイメージ**（workflow の手動起動で `latest` を動かさずに作る `:<コミットの SHA>`）で流す。

🔒 段取りは**所有者と決めてから**行う（[AGENTS.md](../AGENTS.md)「マージの前に必ず読む」。エージェントは VPS に触らず、マージもしない）。
girls-side-analysis の記録（同 §7.4）では、書き込みが止まったのは約 1 分半だった。

### 7.1 事前（resource-server を止めずにできること）

枝のイメージは、データ移行の PR（§8.3 の 3）の枝で workflow「Build and push images」を手で起動して作る（`:<コミットの SHA>`。`latest` は動かない）。

1. 同居先の Postgres に、DATABASE とロールを作る（枝のイメージの `provision.js`。superuser）
2. 枝のイメージの `migrate.js` で、空の DATABASE にマイグレーションを当てる（管理ロール）
3. 枝のイメージの `migrate-from-mysql.js` を **dry-run** で本番の MySQL に当てる。違反 0 件・件数の照合が通ること、§6.3 で直る行の件数を確かめる
4. 本番の env に `PG_*` を**足す**（`MYSQL_*` / `DB_HOST` は残す。§2.2）

girls-side-analysis の切り替え（同 §7.4）で分かったこと:

- 管理ロールの資格情報は、常駐の resource-server の env とは別の env に置く（`migrate.js`・データ移行だけが読む）
- provision の superuser は、DB のコンテナの中からの接続に限った経路で流せば、superuser のパスワードを env に置かずに済む
- 一時コンテナを `--rm` で流すと、終わったときに出力が消える。名前を付けて流し、ログを読んでから消す

### 7.2 切り替え

⚠ 移行本体は `database/package.json` の依存を変えるので、根の `pnpm-lock.yaml` が変わる。`pnpm-lock.yaml` は media-server の `paths` にも入っているので、
**マージで media-server のイメージも作り直され、`latest` が動く**（中身の働きは変わらない）。media-server が入れ替わると配信・視聴が切れる（[02](./02-architecture.md) §3.1）。

0. 前提: #92（管理ページで選択中のチャンネルに削除ボタンを出さない）が main に入っていて、移行本体の枝に main を取り込んである
   （prd/03 §2.1 の記述と next の実装を、マージの時点で一致させるため）
1. **resource-server と media-server の両方**の `latest` の追従を今の版に固定する（固定していれば `latest` が動いても入れ替わらない）
2. 移行本体とデータ移行エントリをマージする → CI が両方のイメージを作り `latest` を動かす
3. resource-server を止める。止まるのは配信の開始・視聴の開始・管理ページ（どれも resource-server を通る）。
   配信中・視聴中の映像は、media-server の固定を外すまで流れ続ける
4. MySQL を `mysqldump` でファイルに残す
5. マージしたイメージの `migrate.js` を流す（未適用のマイグレーションだけを当てる。§7.1 の 2 のあとに移行本体のマイグレーションが変わっていても、
   マージしたコードと Postgres のスキーマを揃える）。§7.1 の 2 に使った枝のコミットとマージしたコミットとで `database/drizzle/` を比べ（`git diff --stat`）、
   新しいマイグレーションのディレクトリが足されただけでなければ（既存のものの中身の変更・削除・名前の変更があれば）、当て直さずに DATABASE を作り直して
   §7.1 の 1 から流す（Postgres はまだ空なので、作り直しで失うものは無い）
6. `migrate-from-mysql.js` を dry-run → `MIGRATE_APPLY=1` で流す
7. resource-server の固定を外し、新しいイメージで起動する。`GET /version` の `commit` を確かめ、管理ページの表示・チャンネルの作成と選択・OBS からの配信を確かめる
8. media-server の固定は、**配信していない時間に**外す（外すと入れ替わり、配信・視聴が切れる）。
   使っているのは所有者と友人だけで、配信の有無を所有者が把握しているので、配信が無ければ 7 と同時に外してよい。
   それまで media-server は旧版のままで、resource-server と版がずれる。両者の間の API（[05](./05-api.md) §2）は移行で変わらないので、ずれても害は無い

### 7.3 戻し方

- 🔒 MySQL には書かないので、**前のイメージに戻せば元どおり動く**。env の `MYSQL_*` は残してあるので、自動の切り戻しでもそのまま動く
- ⚠ **戻すと、切り替え後に Postgres へ書かれた変更（配信 ID の作成・チャンネルの作成と選択）は失われる**
- **1 週間ほど普段どおり動いて問題がなければ、MySQL の DB を消す**（dump は手元に残す）

### 7.4 本番での記録

所有者の明示の依頼により、**この切り替えに限って**、エージェントが VPS の作業とマージを行った（§7 冒頭と AGENTS.md の 🔒 の例外。env の用意は所有者が行い、切り戻すかどうかの判断も所有者に残した）。以後も規則は変わらない。

- **2026-12-06 事前（§7.1）**: 枝のイメージ（#91 の先頭）で provision → マイグレーション → 試し実行の順に流した（resource-server は止めていない）
  - provision の superuser は、DB のコンテナの中からの接続に限った経路で流し、superuser のパスワードを env に置かなかった
  - 管理ロールの資格情報は、常駐の resource-server とは別の env に置いた。試し実行には、それと resource-server の env（server ロールと `MYSQL_*`）を並べて渡した
  - 試し実行: 配信 ID 8 行・チャンネル 9 行。§6.3 の直しは 0 件（視聴用 URL が変わる配信 ID は無い）・違反 0 件・件数一致
  - 同じときに、resource-server と media-server が読む env のファイルの名前を、videmus 全体のものとして付け直した（中身は同じ。WebRTC 専用の名前だった）
- **2026-12-06 切り替え（§7.2）**。書き込みが止まったのは **約 30 秒**（resource-server の停止から新版の起動まで）
  1. #92（削除ボタン）をマージし、移行の 3 つの枝に main を取り込んだ。両方の追従を今の版に固定し、旧イメージに手元のタグを付けた（切り戻し用）
  2. #89 → #90 → #91 の順にマージした。CI が両方のイメージを 2 回作り `latest` を動かしたが、固定していたので入れ替わらなかった
  3. resource-server を止め、MySQL を `mysqldump` で残した
  4. マージしたイメージの `migrate.js`（未適用は無し。枝のイメージから `database/drizzle/` は変わっていない）→ 試し実行 → 確定（違反 0 件・件数一致）
  5. resource-server の固定を外し、新しいイメージで起動した。配信が無いことをログで確かめてから、media-server の固定を外して入れ替えた
- 確認: `GET /version` が #91 のマージコミットを返した。チャンネルの作成日時の合計（UNIX 時刻）と有効な配信 ID の数が MySQL と一致した（時刻帯のずれが無い）。
  `GET /broadcasts/:broadcastId` が新しい DB から読め、現在のチャンネルが自分のチャンネルを指していた。所有者が管理ページの表示を確かめた
- 2026-12-06 リポジトリの後片付け: データ移行のエントリ・`mysql-migration/`・mysql2 を外した（本番イメージからも消える）
- 残り: 本番の側の後片付け（切り替えの 1 週間後）。本番の env の `DB_HOST` / `MYSQL_*`、管理ロールの env の MySQL の行、MySQL の DB、切り戻し用に残したもの

## 8. dev・テスト・PR の分け方

### 8.1 dev

- compose の `database` を Postgres 18（`postgres:18-alpine`）にする。データは今と同じく起動のたびに消す（tmpfs）
- `database-preparation` は `provision` → `migrate` → seed（`addTestData.ts`）の順に流す。**`drizzle-kit push` は使わない**（§4）
- dev の MySQL は compose から外した（データを持たないので、移すものが無い）。データ移行の練習は使い捨てのコンテナで行った（§6.5）

### 8.2 テスト

- 実 Postgres に対して回す（CI は `services: postgres:18`）。テスト用の DATABASE は本番と同じ `provision` と migrator で用意し、**server ロール**で動かす
- 確かめること:
  - 遅延の外部キー: 選択中のチャンネルの削除・他人のチャンネルの選択・null の `current_channel_id` を DB が弾く（23503 / 23502）。配信 ID ごとの削除は通る
  - `lib.ts` の各関数（作成・読み取り・選択・削除の 409）
  - データ移行の変換（UTC の固定・§6.3 の直し）と、書き込み・件数の照合（MySQL 無しに行を注入する）
  - 時刻: Node の `TZ=Asia/Tokyo` で動かしても、既知の UTC の値の行が同じ瞬間として Postgres に入る（§6.2）

### 8.3 PR の分け方

1. **PRD**（本章と、関連する章・索引）
2. **移行本体**: schema・`lib.ts`・マイグレーション・エントリ・dev の compose・CI・テスト。**切り替えまでマージしない**
3. **データ移行エントリ**（§6）。2 の上に積む。dev で練習する。**切り替えまでマージしない**
4. 本番の切り替え（§7。PR ではなく作業）。ここで 2 と 3 をマージする
5. **後片付け**: ✅ リポジトリの側（移行エントリと MySQL のドライバ。dev の旧 MySQL は 2 で外した）は 2026-12-06 に済ませた。本番の側（env の `MYSQL_*`・MySQL の DB）は切り替えの 1 週間後

ほかの章（[02](./02-architecture.md)・[03](./03-data-model.md)・[07](./07-roadmap.md)）の MySQL の記述は 2 で書き換える。

## 9. 決めたこと・未決

- ✅ 本番の配置（2026-12-06）: VPS の Postgres（seseraki・highscore-must-fall と同じインスタンス）に、専用の DATABASE `videmus` を作る（§2）。
  ロール名・`PG_POOL_MAX` は §2.1 の例と既定（`videmus_admin` / `videmus_server`・5）を基本に、所有者が切り替えのときに決める
- ✅ 切り替えの日時（2026-12-06）: 使っているのは所有者と友人だけで、配信の有無を所有者が把握しているので、ごくわずかな例外を除いていつでもよい。
  配信していない時間に行う
- ✅ 管理ページで選択中のチャンネルの削除ボタンを出さない変更（§4.1）は、移行の前に入れる（#92）
