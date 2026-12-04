import { eq, and } from 'drizzle-orm'
import { DrizzleQueryError } from 'drizzle-orm/errors'

import { db } from './index'
import { channels, broadcastIds } from './schema'
import { nanoid } from 'nanoid'
import { v4 as uuid } from 'uuid'

/**
 * 現在のチャンネルの外部キー（手書きのマイグレーションで張っている。prd/08 §4）。
 * 選択中のチャンネルを消そうとすると、この制約の違反（23503）になる
 */
export const CURRENT_CHANNEL_FK = 'broadcast_ids_current_channel_fk'

/** 選択中のチャンネルは削除できない（prd/03 §2.1。API は 409 を返す） */
export class CurrentChannelDeletionError extends Error {
  constructor(channelId: string) {
    super(`channel ${channelId} is the current channel and cannot be deleted`)
    this.name = 'CurrentChannelDeletionError'
  }
}

/** drizzle が包んだ Postgres のエラー（cause を辿る）が、指定の制約の違反か */
const violates = (error: unknown, constraint: string): boolean => {
  let e: unknown = error
  while (e instanceof Error) {
    const pgError = e as Error & { code?: string, constraint?: string }
    if (pgError.code === '23503' && pgError.constraint === constraint) {
      return true
    }
    e = e instanceof DrizzleQueryError || e.cause != null ? e.cause : undefined
  }
  return false
}

export type DeleteBroadcastsChannelsArgs = {
  broadcastId: string,
  channelId: string,
}

/**
 * チャンネルを削除します。選択中のチャンネルなら、DB の外部キーが弾く（遅延の制約なので、コミットのとき）。
 * そのときは CurrentChannelDeletionError を投げる
 */
export const deleteBroadcastsChannels = async ({
  broadcastId,
  channelId,
}: DeleteBroadcastsChannelsArgs) => {
  try {
    await db
      .delete(channels)
      .where(
        and(
          eq(channels.id, channelId),
          eq(channels.broadcastId, broadcastId)
        )
      )
  } catch (error) {
    if (violates(error, CURRENT_CHANNEL_FK)) {
      throw new CurrentChannelDeletionError(channelId)
    }
    throw error
  }
}

export const getBroadcastingStatus = async (broadcastId: string ) =>
  await db.query.broadcastIds.findFirst({
    where: { id: broadcastId }
  });

/**
 * 指定した配信IDの情報を、チャンネルの一覧（作成順）と一緒に取得します
 * broadcastIdはURLに指定されたものを受け取るので、
 * 存在しない値が入る場合をスムーズに扱うため、
 * その場合undefinedを返します
 *
 * currentChannelId は DB が not null と「自分のチャンネルを指す」ことを守っている（prd/08 §4）
 */
export const getBroadcastsById = async (broadcastId: string) =>
  await db.transaction(async (tx) => {
    const broadcastInfo = await tx.query.broadcastIds.findFirst({
      where: { id: broadcastId }
    });
    if (broadcastInfo == null) {
      return undefined;
    }
    const relatedChannels = await tx.query.channels.findMany({
      where: { broadcastId },
      orderBy: { createdTime: "asc" },
    });
    return { ...broadcastInfo, channels: relatedChannels };
  // 2 つの読み取りを同じ時点で行う（MySQL の頃の既定の REPEATABLE READ と同じ）
  }, { isolationLevel: 'repeatable read', accessMode: 'read only' });

export const updateBroadcastsChannelsCurrent = async (
  broadcastId: string,
  newCurrentChannelId: string,
) => {
  const test = await db.query.channels.findFirst({
    where: {
      AND: [
        { broadcastId },
        { id: newCurrentChannelId },
      ]
    }
  })

  if (test == null) {
    throw new Error(`Cannot find specified channel: ${newCurrentChannelId}`)
  }

  await db
    .update(broadcastIds)
    .set({ currentChannelId: newCurrentChannelId })
    .where(eq(broadcastIds.id, broadcastId));
}

/**
 * 配信IDを作ります（無効の状態で）。既定のチャンネルを 1 つ作り、それを現在のチャンネルにする。
 * 配信IDとチャンネルは互いを参照するので、同じトランザクションで入れる（外部キーの検査はコミットのとき）
 */
export const createBroadcast = async () => {
  const newBroadcastId = uuid();
  const newChannelId = nanoid();

  await db.transaction(async (tx) => {
    await tx.insert(broadcastIds)
      .values({
        id: newBroadcastId,
        isAvailable: false,
        currentChannelId: newChannelId,
      });
    await tx.insert(channels)
      .values({
        id: newChannelId,
        broadcastId: newBroadcastId,
      });
  });

  return { newBroadcastId };
}

type UpdateBroadcastsChannelsArgs = {
  broadcastId: string,
  params: { name: string, description: string },
}

export const updateBroadcastsChannels = async ({
  broadcastId,
  params,
}: UpdateBroadcastsChannelsArgs) => {
  await db.insert(channels).values({
    broadcastId,
    id: nanoid(),
    ...params
  });
}

export type PatchBroadcastsChannelsArgs = {
  broadcastId: string,
  channelId: string,
  params: { name?: string, description?: string },
}

/**
 * 既存配信チャンネルのデータを更新します
 */
export const patchBroadcastsChannels = async ({
  broadcastId,
  channelId,
  params,
}: PatchBroadcastsChannelsArgs) => {
  await db
    .update(channels)
    .set(params)
    .where(
      and(
        eq(channels.id, channelId),
        eq(channels.broadcastId, broadcastId)
      )
    )
}
