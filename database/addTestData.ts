// 開発用のテストデータ（.env.database の TEST_BROADCAST_ID / TEST_CHANNEL_ID）を入れる。server ロールで流す
import {
  broadcastIds,
  channels,
} from './db/schema';
import { db, client } from './db';

if ( process.env.TEST_BROADCAST_ID == null
  || process.env.TEST_CHANNEL_ID == null
) {
  throw new Error('both TEST_BROADCAST_ID and TEST_CHANNEL_ID should be specified!');
}

// 配信 ID とチャンネルは互いを参照するので、同じトランザクションで入れる（外部キーの検査はコミットのとき。prd/08 §4）。
// ⚠️ トランザクションの中では必ず tx を使う（db を使うと、プールの別の接続で流れる）
await db.transaction(async (tx) => {
  await tx.insert(broadcastIds)
    .values({
      id: process.env.TEST_BROADCAST_ID!,
      isAvailable: true,
      currentChannelId: process.env.TEST_CHANNEL_ID!,
    });
  await tx.insert(channels)
    .values({
      id: process.env.TEST_CHANNEL_ID!,
      broadcastId: process.env.TEST_BROADCAST_ID!,
      name: 'テスト用',
      description: '動作テスト用のチャンネルです',
    });
});

await client.end();
