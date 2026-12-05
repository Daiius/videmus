// データ移行の変換（prd/08-postgres.md §6.2・§6.3）。DB に触らない
import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import { convert, parseUtcDatetime, type MysqlChannelRow } from './convert'

const ch = (id: string, broadcastId: string, createdTime: string): MysqlChannelRow =>
  ({ id, broadcast_id: broadcastId, name: id, description: '', created_time: createdTime })

describe('parseUtcDatetime', () => {
  it('Node の TZ が Asia/Tokyo でも、UTC として解釈する（§6.2）', () => {
    const saved = process.env.TZ
    process.env.TZ = 'Asia/Tokyo'
    try {
      // 前提: このプロセスは本当に Asia/Tokyo で動いている（そうでなければ、この確かめは意味が無い）
      assert.equal(new Date(Date.UTC(2026, 0, 1)).getTimezoneOffset(), -540)
      assert.equal(parseUtcDatetime('2026-01-02 03:04:05').toISOString(), '2026-01-02T03:04:05.000Z')
      assert.equal(parseUtcDatetime('2026-01-02 03:04:05.250').toISOString(), '2026-01-02T03:04:05.250Z')
    } finally {
      if (saved == null) delete process.env.TZ
      else process.env.TZ = saved
    }
  })

  it('想定外の形は throw する（値をメッセージに出さない）', () => {
    assert.throws(() => parseUtcDatetime('2026-01-02T03:04:05Z'), (e: Error) => !e.message.includes('2026'))
  })
})

describe('convert', () => {
  const now = new Date('2026-12-05T00:00:00Z')

  it('自分のチャンネルを指す行は、そのまま移す。is_available は boolean に', () => {
    const r = convert(
      [{ id: 'b1', is_available: 1, current_channel_id: 'c2' }, { id: 'b2', is_available: 0, current_channel_id: 'c3' }],
      [ch('c1', 'b1', '2026-01-01 00:00:00'), ch('c2', 'b1', '2026-01-02 00:00:00'), ch('c3', 'b2', '2026-01-01 00:00:00')],
      now,
    )
    assert.deepEqual(r.broadcasts, [
      { id: 'b1', isAvailable: true, currentChannelId: 'c2' },
      { id: 'b2', isAvailable: false, currentChannelId: 'c3' },
    ])
    assert.equal(r.channels.length, 3)
    assert.deepEqual(r.fixes, { nullCurrent: 0, danglingCurrent: 0, createdDefaultChannel: 0 })
  })

  it('null と、自分のチャンネルでないもの（消したチャンネル・他人のチャンネル）は、最も古いチャンネルにする（§6.3）', () => {
    const r = convert(
      [
        { id: 'b1', is_available: 1, current_channel_id: null },
        { id: 'b2', is_available: 1, current_channel_id: 'deleted' },
        { id: 'b3', is_available: 1, current_channel_id: 'c1' },
      ],
      [
        ch('c1', 'b1', '2026-01-02 00:00:00'), ch('c0', 'b1', '2026-01-01 00:00:00'),
        ch('c5', 'b2', '2026-01-01 00:00:00'), ch('c4', 'b2', '2026-01-01 00:00:00'),
        ch('c6', 'b3', '2026-01-01 00:00:00'),
      ],
      now,
    )
    // b2 は作成日時が同じなので ID の順で c4
    assert.deepEqual(r.broadcasts.map((b) => b.currentChannelId), ['c0', 'c4', 'c6'])
    assert.deepEqual(r.fixes, { nullCurrent: 1, danglingCurrent: 2, createdDefaultChannel: 0 })
  })

  it('チャンネルが無い配信 ID には、既定のチャンネルを作って現在のチャンネルにする', () => {
    const r = convert([{ id: 'b1', is_available: 0, current_channel_id: null }], [], now)
    assert.equal(r.channels.length, 1)
    const created = r.channels[0]!
    assert.equal(r.broadcasts[0]!.currentChannelId, created.id)
    assert.equal(created.broadcastId, 'b1')
    assert.equal(created.name, 'チャンネル名')
    assert.equal(created.createdTime, now)
    assert.deepEqual(r.fixes, { nullCurrent: 1, danglingCurrent: 0, createdDefaultChannel: 1 })
  })
})
