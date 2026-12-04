import { nanoid } from 'nanoid'

/**
 * MySQL の行を、Postgres に入れる行に直す（prd/08-postgres.md §6.2・§6.3）。DB に触らない純粋な関数だけを置く。
 *
 * ⚠️ 戻り値・エラー・ログに配信 ID を出さない（配信者の身分証。prd/06）。数えるのは件数だけ。
 */

/** MySQL から読んだままの行（mysql2 の `dateStrings: true`。tinyint(1) は数値で来る） */
export type MysqlBroadcastRow = {
  id: string
  is_available: number
  current_channel_id: string | null
}
export type MysqlChannelRow = {
  id: string
  broadcast_id: string
  name: string
  description: string
  /** セッションを UTC に固定して読んだ `YYYY-MM-DD HH:MM:SS`（§6.2） */
  created_time: string
}

export type BroadcastRow = { id: string, isAvailable: boolean, currentChannelId: string }
export type ChannelRow = { id: string, broadcastId: string, name: string, description: string, createdTime: Date }

/** §6.3 で直した件数（配信 ID は出さない） */
export type Fixes = {
  /** current_channel_id が null だったので、最も古いチャンネルにした */
  nullCurrent: number
  /** 自分のチャンネルを指していなかった（消したチャンネルなど）ので、最も古いチャンネルにした。⚠ 視聴用 URL が変わる */
  danglingCurrent: number
  /** チャンネルが 1 つも無かったので、既定のチャンネルを作った */
  createdDefaultChannel: number
}

const MYSQL_DATETIME = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2}):(\d{2})(\.\d+)?$/

/**
 * MySQL の `TIMESTAMP` の文字列（セッションを UTC に固定して読んだもの）を、**UTC として**解釈する。
 * Node のプロセスの時刻帯（`TZ`）に左右されない（§6.2。`new Date('YYYY-MM-DD HH:MM:SS')` は TZ で解釈するので使わない）
 */
export const parseUtcDatetime = (value: string): Date => {
  const m = MYSQL_DATETIME.exec(value)
  if (m == null) {
    throw new Error(`created_time の形が想定外（YYYY-MM-DD HH:MM:SS ではない）`)
  }
  const [, y, mo, d, h, mi, s, frac] = m
  const ms = frac ? Math.round(Number(`0${frac}`) * 1000) : 0
  return new Date(Date.UTC(Number(y), Number(mo) - 1, Number(d), Number(h), Number(mi), Number(s), ms))
}

/** 既定のチャンネル（schema の既定値と同じ。lib.ts の createBroadcast が作るものと同じ） */
const defaultChannel = (broadcastId: string, now: Date): ChannelRow => ({
  id: nanoid(),
  broadcastId,
  name: 'チャンネル名',
  description: '',
  createdTime: now,
})

/**
 * 2 表を変換し、相互参照（prd/08 §4）を満たさない配信 ID を直す（§6.3。MySQL の頃の getBroadcastsById が null のときに使った規則）:
 * - current_channel_id が null、または自分のチャンネルを指していない → 最も古いチャンネル（作成日時・同じなら ID の順）
 * - チャンネルが 1 つも無い → 既定のチャンネルを作って、それにする
 */
export const convert = (
  broadcasts: MysqlBroadcastRow[],
  mysqlChannels: MysqlChannelRow[],
  now: Date = new Date(),
): { broadcasts: BroadcastRow[], channels: ChannelRow[], fixes: Fixes } => {
  const channels: ChannelRow[] = mysqlChannels.map((c) => ({
    id: c.id,
    broadcastId: c.broadcast_id,
    name: c.name,
    description: c.description,
    createdTime: parseUtcDatetime(c.created_time),
  }))

  const byBroadcast = new Map<string, ChannelRow[]>()
  for (const c of channels) {
    const list = byBroadcast.get(c.broadcastId) ?? []
    list.push(c)
    byBroadcast.set(c.broadcastId, list)
  }
  const oldest = (list: ChannelRow[]) =>
    [...list].sort((a, b) =>
      a.createdTime.getTime() - b.createdTime.getTime() || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))[0]

  const fixes: Fixes = { nullCurrent: 0, danglingCurrent: 0, createdDefaultChannel: 0 }
  const out: BroadcastRow[] = broadcasts.map((b) => {
    const own = byBroadcast.get(b.id) ?? []
    const current = b.current_channel_id
    if (current != null && own.some((c) => c.id === current)) {
      return { id: b.id, isAvailable: b.is_available !== 0, currentChannelId: current }
    }
    if (current == null) fixes.nullCurrent++
    else fixes.danglingCurrent++
    let target = oldest(own)
    if (target == null) {
      target = defaultChannel(b.id, now)
      channels.push(target)
      fixes.createdDefaultChannel++
    }
    return { id: b.id, isAvailable: b.is_available !== 0, currentChannelId: target.id }
  })
  return { broadcasts: out, channels, fixes }
}
