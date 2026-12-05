// データ移行の書き込み・検査・照合（prd/08-postgres.md §6.4）を、実 Postgres に対して確かめる（MySQL 無しに行を注入する）。
// 本番と同じ provision とマイグレーションで用意した DATABASE に、管理ロールで繋ぐ
import assert from 'node:assert/strict'
import { after, before, beforeEach, describe, it } from 'node:test'
import pg from 'pg'

import { connectionConfig } from '../db/connection'
import { setupTestDb } from '../db/testDb'
import type { BroadcastRow, ChannelRow } from './convert'
import { writePostgres } from './write'

let drop: () => Promise<void>
let client: pg.Client

before(async () => {
  drop = await setupTestDb()
  client = new pg.Client(connectionConfig('admin'))
  await client.connect()
})
after(async () => {
  await client.end()
  await drop()
})
beforeEach(async () => {
  await client.query('truncate broadcast_ids, channels')
})

const broadcastId = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`
const rows = (n: number) => {
  const broadcasts: BroadcastRow[] = []
  const channels: ChannelRow[] = []
  for (let i = 0; i < n; i++) {
    broadcasts.push({ id: broadcastId(i), isAvailable: i % 2 === 0, currentChannelId: `ch-${i}` })
    channels.push({ id: `ch-${i}`, broadcastId: broadcastId(i), name: `n${i}`, description: '', createdTime: new Date(Date.UTC(2026, 0, 1, 0, 0, i)) })
  }
  return { broadcasts, channels }
}
const count = async (table: string) => Number((await client.query(`select count(*) as n from ${table}`)).rows[0].n)

describe('writePostgres', () => {
  it('dry-run は検査と照合まで通して ROLLBACK する（何も残らない）', async () => {
    const r = rows(3)
    const report = await writePostgres(client, { ...r, expected: { broadcasts: 3, channels: 3 }, apply: false })
    assert.deepEqual(report, { outcome: 'rolled-back', counts: { broadcasts: 3, channels: 3 } })
    assert.equal(await count('broadcast_ids'), 0)
  })

  it('apply は COMMIT する。日時は同じ瞬間として入る。2 回目は「空ではない」で何も書かずに中止する', async () => {
    const r = rows(1200) // 束（500 行）をまたぐ
    const report = await writePostgres(client, { ...r, expected: { broadcasts: 1200, channels: 1200 }, apply: true })
    assert.equal(report.outcome, 'committed')
    const t = await client.query(`select created_time from channels where id = 'ch-7'`)
    assert.equal((t.rows[0].created_time as Date).toISOString(), '2026-01-01T00:00:07.000Z')
    const again = await writePostgres(client, { ...r, expected: { broadcasts: 1200, channels: 1200 }, apply: true })
    assert.equal(again.outcome, 'refused')
    assert.equal(await count('broadcast_ids'), 1200)
  })

  it('相互参照の違反（自分のチャンネルを指していない）は失敗にし、ROLLBACK する。理由に値を出さない', async () => {
    const r = rows(2)
    r.broadcasts[0]!.currentChannelId = 'ch-1' // 他人のチャンネル
    const report = await writePostgres(client, { ...r, expected: { broadcasts: 2, channels: 2 }, apply: true })
    assert.equal(report.outcome, 'failed')
    assert.ok(report.outcome === 'failed' && report.reason.includes('broadcast_ids_current_channel_fk'))
    assert.ok(report.outcome === 'failed' && !report.reason.includes(broadcastId(0)))
    assert.equal(await count('broadcast_ids'), 0)
  })

  it('件数が合わなければ apply でも ROLLBACK する', async () => {
    const r = rows(2)
    const report = await writePostgres(client, { ...r, expected: { broadcasts: 3, channels: 2 }, apply: true })
    assert.equal(report.outcome, 'failed')
    assert.equal(await count('broadcast_ids'), 0)
  })
})
