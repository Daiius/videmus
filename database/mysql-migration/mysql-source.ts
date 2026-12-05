import mysql from 'mysql2/promise'

import type { MysqlBroadcastRow, MysqlChannelRow } from './convert'

/**
 * MySQL から 2 表を読む（prd/08-postgres.md §6.1・§6.2）。🔒 **書かない**。
 *
 * - 🔴 時刻帯を、セッションとドライバの両方で UTC に固定する。
 *   - セッション: 最初の SELECT より前に `time_zone = '+00:00'`。読み返して UTC でなければ何も読まずに throw する
 *   - ドライバ: `dateStrings: true` で文字列のまま受ける（Date にしない）。UTC としての解釈は convert.ts が行う
 * - `START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY`: 2 表を同じ時点で読む
 *
 * 接続先は `MYSQL_HOST`（無ければ MySQL の頃の `DB_HOST`）/ `MYSQL_PORT` / `MYSQL_USER` / `MYSQL_PASSWORD` / `MYSQL_DATABASE`。
 */
export const readMysql = async (env: NodeJS.ProcessEnv = process.env) => {
  const required = (name: string) => {
    const value = env[name]
    if (!value) throw new Error(`${name} が未設定です（prd/08-postgres.md §2.2）`)
    return value
  }
  const connection = await mysql.createConnection({
    host: env.MYSQL_HOST ?? required('DB_HOST'),
    port: env.MYSQL_PORT ? Number(env.MYSQL_PORT) : 3306,
    user: required('MYSQL_USER'),
    password: required('MYSQL_PASSWORD'),
    database: required('MYSQL_DATABASE'),
    dateStrings: true,
  })
  try {
    await connection.query(`SET time_zone = '+00:00'`)
    const [tz] = await connection.query<mysql.RowDataPacket[]>('SELECT @@session.time_zone AS tz')
    if (tz[0]?.tz !== '+00:00') {
      throw new Error(`MySQL のセッションの時刻帯が UTC にならない（${String(tz[0]?.tz)}）。何も読まずに中止する（§6.2）`)
    }
    await connection.query('START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY')
    const [broadcasts] = await connection.query<mysql.RowDataPacket[]>(
      'SELECT id, is_available, current_channel_id FROM BroadcastIds',
    )
    const [channels] = await connection.query<mysql.RowDataPacket[]>(
      'SELECT id, broadcast_id, name, description, created_time FROM Channels',
    )
    await connection.query('COMMIT')
    return {
      broadcasts: broadcasts as unknown as MysqlBroadcastRow[],
      channels: channels as unknown as MysqlChannelRow[],
    }
  } finally {
    await connection.end()
  }
}
