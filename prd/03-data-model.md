# 03. データモデル

永続化するのは **配信 ID とチャンネル**だけ。配信中の状態（mediasoup のリソース、視聴者数）は
media-server のメモリにだけあり、DB には書かない（[04](./04-media.md) §2）。
スキーマは `database/db/schema.ts`、操作は `database/db/lib.ts`。

## 1. テーブル

### 1.1 `broadcast_ids`（配信 ID）

| 列 | 型 | 制約 | 意味 |
|---|---|---|---|
| `id` | varchar(36) | PK, not null | 配信 ID（UUID v4） |
| `is_available` | boolean | not null | 有効か。作成時は false、管理者が true にする |
| `current_channel_id` | varchar(21) | not null。`(id, current_channel_id)` → `channels (broadcast_id, id)` の外部キー（遅延。§2） | 現在のチャンネル（§2） |

### 1.2 `channels`（チャンネル）

| 列 | 型 | 制約 | 意味 |
|---|---|---|---|
| `id` | varchar(21) | PK, not null | チャンネル ID（nanoid）。視聴用 URL に入る |
| `broadcast_id` | varchar(36) | not null, FK → `broadcast_ids.id`（update / delete とも cascade）。`(broadcast_id, id)` は UNIQUE（§2 の外部キーの参照先） | 持ち主の配信 ID |
| `name` | varchar(256) | not null, 既定 `'チャンネル名'` | 表示名。API は 254 文字までに制限する |
| `description` | varchar(1024) | not null, 既定 `''` | 説明（UI では今は編集できない） |
| `created_time` | timestamptz | not null, 既定 now | 作成日時。チャンネルの並び順に使う |

- 1 配信 ID あたりのチャンネルは **最大 5**。**gap**: UI でしか制限しておらず、API は検査しない。
- 1 配信 ID には**常に 1 つ以上**のチャンネルがある（現在のチャンネルが必ずあり、それは消せない。§2）。UI は残り 1 つのときに削除ボタンを出さない。
- 検討時の理想形では `name` を一意にしていたが、実装では一意制約を付けていない。

## 2. 相互参照（DB が守る）

「配信 ID は必ず現在のチャンネルを 1 つ持ち、それは自分のチャンネルである」を DB が守る（[08](./08-postgres.md) §4）。

- `current_channel_id` は not null で、`(id, current_channel_id)` → `channels (broadcast_id, id)` の外部キーを張る
  （制約名 `broadcast_ids_current_channel_fk`）。他人のチャンネルや存在しないチャンネルは指せない
- `broadcast_ids` と `channels` は互いを参照するので、外部キーは **`DEFERRABLE INITIALLY DEFERRED`**（検査はコミットのとき）。
  新しい配信 ID は、1 トランザクションで配信 ID と既定のチャンネルを入れる（`createBroadcast`）
- ⚠ drizzle は外部キーの `DEFERRABLE` を書けないので、この制約は手書きのマイグレーションにあり、`schema.ts` には無い（コメントで示す）。
  `drizzle-kit push` は使わない（DB を `schema.ts` に合わせようとして、この制約を消す）
- MySQL の頃は deferred constraint が無く、`current_channel_id` を nullable・外部キー無しにして、読むときに補っていた（`getBroadcastsById`）。今は補う処理は無い

### 2.1 選択中のチャンネルの削除

**選択中のチャンネルは削除できない。** §2 の外部キーが弾き、API は **409** を返す（[05](./05-api.md) §1.5）。
配信 ID ごと消すとき（チャンネルは cascade で消える）は、参照する側の行も消えるので通る。
⚠ 管理ページは、選択中のチャンネルにも削除ボタンを出している（出さないのは残り 1 つのときだけ）。押すと 409 で失敗する
（ボタンを出さない変更は別に行う。[08](./08-postgres.md) §9）。

### 2.2 チャンネルの削除で視聴用 URL が失効しない（gap）

**チャンネルを削除したら、その視聴用 URL では見られなくなること**（あるべき姿）。
「URL を知っていること」が権限なので（[06](./06-auth-and-trust.md) §1）、チャンネルの削除は URL の失効の手段でもある。
**gap**: 視聴の可否は media-server のメモリ上の視聴用 ID だけで決まり、DB のチャンネルの有無を見ない。
選択中のチャンネルは DB が消させない（§2.1）が、配信中の切り替えが届かない現状（[04](./04-media.md) §2.3、G1）では、配信に使われているチャンネルが
選択中でないことがある。それを削除しても、配信が続くあいだは見られる。

失効させるには、次の 2 つを両方満たす。

1. **配信に使われているチャンネルは削除させない。** 判断には DB の選択状態（`current_channel_id`）だけでなく、
   media-server が配信中に使っている視聴用 ID も使う。配信中の切り替えが届かない現状（[04](./04-media.md) §2.3、G1）では
   両者がずれることがあり、DB の選択状態だけで判断すると、配信に使われているチャンネルを削除できてしまう
   （例: A で配信を始めてから B を選ぶと、DB は B・media-server は A のまま。ここで A を削除できる）。
2. **視聴を始めるとき、そのチャンネルが DB に存在するかを確かめる。** 1. の前提が崩れても、削除したチャンネルの URL からの
   新しい視聴を断れるようにするため。
