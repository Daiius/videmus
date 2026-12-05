// lib.ts と、DB が守る相互参照（prd/08-postgres.md §4・§8.2）を、実 Postgres に対して確かめる。
// 本番と同じ provision とマイグレーションで用意した DATABASE に、server ロール（DML のみ）で繋ぐ。
import assert from 'node:assert/strict'
import { after, before, describe, it } from 'node:test'

import { setupTestDb } from './testDb'

const drop = await setupTestDb()
// テスト用の DATABASE を env に入れたあとで import する（db/index は import のときに env を読む）
const lib = await import('./lib')
const { db, client } = await import('./index')
const { broadcastIds, channels } = await import('./schema')
const { eq, sql } = await import('drizzle-orm')

/** Postgres のエラー（drizzle が包んだものは cause を辿る）の SQLSTATE と制約名 */
const pgError = (error: unknown) => {
  let e: unknown = error
  while (e instanceof Error) {
    const { code, constraint } = e as Error & { code?: string, constraint?: string }
    if (code != null) return { code, constraint }
    e = e.cause
  }
  return undefined
}

const create = async () => {
  const { newBroadcastId } = await lib.createBroadcast()
  const info = await lib.getBroadcastsById(newBroadcastId)
  assert.ok(info)
  return info
}

after(async () => {
  await client.end()
  await drop()
})

describe('lib', () => {
  it('createBroadcast: 無効の配信 ID と、それを現在のチャンネルにした既定のチャンネルが 1 つできる', async () => {
    const info = await create()
    assert.equal(info.isAvailable, false)
    assert.equal(info.channels.length, 1)
    assert.equal(info.currentChannelId, info.channels[0]!.id)
    assert.equal(info.channels[0]!.name, 'チャンネル名')
  })

  it('getBroadcastsById: 無い配信 ID は undefined。チャンネルは作成順', async () => {
    assert.equal(await lib.getBroadcastsById('00000000-0000-4000-8000-000000000000'), undefined)
    const info = await create()
    await lib.updateBroadcastsChannels({ broadcastId: info.id, params: { name: 'b', description: '' } })
    await lib.updateBroadcastsChannels({ broadcastId: info.id, params: { name: 'c', description: '' } })
    const again = await lib.getBroadcastsById(info.id)
    assert.deepEqual(again?.channels.map((c) => c.name), ['チャンネル名', 'b', 'c'])
  })

  it('deleteBroadcastsChannels: 選択中のチャンネルは消せない（CurrentChannelDeletionError。行は残る）', async () => {
    const info = await create()
    await assert.rejects(
      lib.deleteBroadcastsChannels({ broadcastId: info.id, channelId: info.currentChannelId }),
      lib.CurrentChannelDeletionError,
    )
    assert.equal((await lib.getBroadcastsById(info.id))?.channels.length, 1)
  })

  it('deleteBroadcastsChannels: 選択していないチャンネルは消せる', async () => {
    const info = await create()
    await lib.updateBroadcastsChannels({ broadcastId: info.id, params: { name: 'x', description: '' } })
    const other = (await lib.getBroadcastsById(info.id))!.channels.find((c) => c.id !== info.currentChannelId)!
    await lib.deleteBroadcastsChannels({ broadcastId: info.id, channelId: other.id })
    assert.deepEqual((await lib.getBroadcastsById(info.id))?.channels.map((c) => c.id), [info.currentChannelId])
  })

  it('updateBroadcastsChannelsCurrent: 自分のチャンネルに切り替えられる。他人のチャンネルは断る', async () => {
    const a = await create()
    const b = await create()
    await lib.updateBroadcastsChannels({ broadcastId: a.id, params: { name: 'second', description: '' } })
    const second = (await lib.getBroadcastsById(a.id))!.channels.find((c) => c.name === 'second')!
    await lib.updateBroadcastsChannelsCurrent(a.id, second.id)
    assert.equal((await lib.getBroadcastsById(a.id))?.currentChannelId, second.id)
    await assert.rejects(lib.updateBroadcastsChannelsCurrent(a.id, b.currentChannelId))
  })
})

describe('DB が守る相互参照（アプリの検査を通らない書き込み）', () => {
  it('他人のチャンネルを現在のチャンネルにできない（23503）', async () => {
    const a = await create()
    const b = await create()
    await assert.rejects(
      db.update(broadcastIds).set({ currentChannelId: b.currentChannelId }).where(eq(broadcastIds.id, a.id)),
      (e) => pgError(e)?.code === '23503' && pgError(e)?.constraint === lib.CURRENT_CHANNEL_FK,
    )
  })

  it('チャンネルの無い配信 ID は入れられない（コミットのときに 23503）', async () => {
    await assert.rejects(
      db.insert(broadcastIds).values({ id: '00000000-0000-4000-8000-000000000001', isAvailable: false, currentChannelId: 'no-such-channel' }),
      (e) => pgError(e)?.code === '23503',
    )
  })

  it('current_channel_id は null にできない（23502）', async () => {
    const a = await create()
    await assert.rejects(
      db.execute(sql`update broadcast_ids set current_channel_id = null where id = ${a.id}`),
      (e) => pgError(e)?.code === '23502',
    )
  })

  it('配信 ID ごとの削除は通る（チャンネルは cascade で消える）', async () => {
    const a = await create()
    await db.delete(broadcastIds).where(eq(broadcastIds.id, a.id))
    assert.equal((await db.select().from(channels).where(eq(channels.broadcastId, a.id))).length, 0)
  })

  it('server ロールは表を作れない（DDL は管理ロールだけ。42501）', async () => {
    await assert.rejects(
      db.execute(sql`create table should_not_exist (id int)`),
      (e) => pgError(e)?.code === '42501',
    )
  })
})
