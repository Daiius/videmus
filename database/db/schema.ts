import {
  pgTable,
  varchar,
  boolean,
  timestamp,
  unique,
} from 'drizzle-orm/pg-core'

/**
 * 配信IDテーブル
 *
 * 配信用のIDと有効/無効のフラグ、現在のチャンネルを組で管理します
 *
 * ⚠️ `(id, current_channel_id)` → `channels (broadcast_id, id)` の外部キー
 * （`broadcast_ids_current_channel_fk`。DEFERRABLE INITIALLY DEFERRED）は、ここには書かない。
 * drizzle は外部キーの DEFERRABLE を書けないので、手書きのマイグレーションで足している（prd/08 §4）。
 * そのため `drizzle-kit push` は使わない（DB を schema に合わせようとして、この制約を消す）。
 * 現在のチャンネルは、必ず自分のチャンネルを指す（コミットのときに DB が検査する）
 */
export const broadcastIds = pgTable(
  'broadcast_ids',
  {
    id:
      varchar('id', { length: 36 })
        .notNull()
        .primaryKey(),
    isAvailable:
      boolean('is_available')
        .notNull(),
    currentChannelId:
      varchar('current_channel_id', { length: 21 })
        .notNull(),
  }
);

/**
 * 配信チャンネルテーブル
 *
 * 配信ID毎に、複数の配信チャンネルを作れます
 * 配信チャンネルIDは視聴用URLに使用されます
 * チャンネル名と説明も追記できます
 */
export const channels = pgTable(
  'channels',
  {
    id:
      varchar('id', { length: 21 })
        .notNull()
        .primaryKey(),
    broadcastId:
      varchar('broadcast_id', { length: 36 })
        .notNull()
        .references(() => broadcastIds.id, {
          onUpdate: 'cascade',
          onDelete: 'cascade',
        }),
    name:
      varchar('name', { length: 256 })
        .notNull()
        .default('チャンネル名'),
    description:
      varchar('description', { length: 1024 })
        .notNull()
        .default(''),
    createdTime:
      timestamp('created_time', { mode: 'date', withTimezone: true })
        .notNull()
        .defaultNow(),
  },
  (t) => [
    // broadcast_ids の複合の外部キー（current_channel_id が自分のチャンネルを指す）の参照先
    unique('channels_broadcast_id_id_key').on(t.broadcastId, t.id),
  ],
);
