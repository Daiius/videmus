import type pg from 'pg'

import type { BroadcastRow, ChannelRow } from './convert'

/**
 * 変換した行を Postgres に入れる（prd/08-postgres.md §6.1・§6.4）。**管理ロール**の接続で、全体を 1 トランザクションで流す。
 *
 * - 入れる前に、移行先が「遅延の外部キーがある・2 表とも空」であることを確かめる。違えば何も書かずに中止（二重実行・取り違えの防止）
 * - 入れたあと、遅延の制約もその場で検査し（`SET CONSTRAINTS ALL IMMEDIATE`）、表ごとの件数を照合する
 * - `apply` でなければ（既定）、最後に ROLLBACK する。違反か不一致があれば apply でも ROLLBACK する
 * - ⚠️ エラーの報告は表・SQLSTATE・制約名だけ。Postgres のエラーの detail（値そのものを含む）は出さない（配信 ID を出さないため）
 */
export type WriteInput = {
  broadcasts: BroadcastRow[]
  channels: ChannelRow[]
  /** 照合に使う件数（MySQL の件数 + §6.3 で作ったチャンネル） */
  expected: { broadcasts: number, channels: number }
  apply: boolean
}

export type WriteReport =
  | { outcome: 'committed' | 'rolled-back', counts: { broadcasts: number, channels: number } }
  | { outcome: 'refused', reason: string }
  | { outcome: 'failed', reason: string }

const BATCH = 500

/** 失敗の説明（値を含めない） */
const describe = (stage: string, error: unknown) => {
  const { code, constraint, table } = (error ?? {}) as { code?: string, constraint?: string, table?: string }
  return `${stage}: SQLSTATE ${code ?? '?'}${table ? `・表 ${table}` : ''}${constraint ? `・制約 ${constraint}` : ''}`
}

const insertBatches = async <T>(
  client: pg.Client,
  table: string,
  columns: string[],
  rows: T[],
  values: (row: T) => unknown[],
) => {
  for (let i = 0; i < rows.length; i += BATCH) {
    const chunk = rows.slice(i, i + BATCH)
    const params: unknown[] = []
    const tuples = chunk.map((row) => {
      const v = values(row)
      const placeholders = v.map((x) => {
        params.push(x)
        return `$${params.length}`
      })
      return `(${placeholders.join(', ')})`
    })
    await client.query(`insert into ${table} (${columns.join(', ')}) values ${tuples.join(', ')}`, params)
  }
}

const count = async (client: pg.Client, table: string) =>
  Number((await client.query<{ n: string }>(`select count(*) as n from ${table}`)).rows[0]!.n)

export const writePostgres = async (client: pg.Client, input: WriteInput): Promise<WriteReport> => {
  await client.query('begin')
  try {
    // --- 移行先の確認 ---
    const fk = await client.query<{ condeferrable: boolean, condeferred: boolean }>(
      `select condeferrable, condeferred from pg_constraint
        where conname = 'broadcast_ids_current_channel_fk' and conrelid = 'broadcast_ids'::regclass`,
    )
    if (!fk.rows[0]?.condeferrable || !fk.rows[0]?.condeferred) {
      await client.query('rollback')
      return { outcome: 'refused', reason: '遅延の外部キー（broadcast_ids_current_channel_fk）が無い。マイグレーションを先に当てる' }
    }
    const before = { broadcasts: await count(client, 'broadcast_ids'), channels: await count(client, 'channels') }
    if (before.broadcasts !== 0 || before.channels !== 0) {
      await client.query('rollback')
      return { outcome: 'refused', reason: `移行先が空ではない（broadcast_ids ${before.broadcasts} 行・channels ${before.channels} 行）。何も書かずに中止する` }
    }

    // --- 書き込み（配信 ID → チャンネル。現在のチャンネルの外部キーは遅延なので、この順で入る） ---
    let stage = 'broadcast_ids への書き込み'
    try {
      await insertBatches(client, 'broadcast_ids', ['id', 'is_available', 'current_channel_id'], input.broadcasts,
        (b) => [b.id, b.isAvailable, b.currentChannelId])
      stage = 'channels への書き込み'
      await insertBatches(client, 'channels', ['id', 'broadcast_id', 'name', 'description', 'created_time'], input.channels,
        (c) => [c.id, c.broadcastId, c.name, c.description, c.createdTime])
      stage = '遅延の制約の検査'
      await client.query('set constraints all immediate')
    } catch (error) {
      await client.query('rollback')
      return { outcome: 'failed', reason: describe(stage, error) }
    }

    // --- 照合 ---
    const after = { broadcasts: await count(client, 'broadcast_ids'), channels: await count(client, 'channels') }
    if (after.broadcasts !== input.expected.broadcasts || after.channels !== input.expected.channels) {
      await client.query('rollback')
      return {
        outcome: 'failed',
        reason: `件数が合わない（broadcast_ids ${after.broadcasts}/${input.expected.broadcasts}・channels ${after.channels}/${input.expected.channels}）`,
      }
    }

    await client.query(input.apply ? 'commit' : 'rollback')
    return { outcome: input.apply ? 'committed' : 'rolled-back', counts: after }
  } catch (error) {
    await client.query('rollback').catch(() => {})
    throw error
  }
}
