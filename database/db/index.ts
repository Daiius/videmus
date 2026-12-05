import pg from 'pg'
import { connectionConfig, createDb } from './connection'

/**
 * server ロールの接続（DML のみ。prd/08-postgres.md §2）。接続は最初のクエリまで張られない
 * （設定の読み取りは import のとき。PG_* が無ければここで throw する）。
 *
 * プールの上限は同居先の Postgres の `max_connections` をほかのプロジェクトと分け合うので小さく明示する
 * （node-postgres の既定は 10。§2.1）。`PG_POOL_MAX` で差し替えられる。
 */
export const client = new pg.Pool({
  ...connectionConfig('server'),
  max: process.env.PG_POOL_MAX ? Number(process.env.PG_POOL_MAX) : 5,
})

// 🔒 アイドルの接続が DB 側で切られたとき（Postgres の再起動・`pg_terminate_backend`・ネットワーク断）、
// Pool は 'error' を emit する。リスナーが無いと未処理の例外で**プロセスごと落ちる**（停止の手順も通らない）。
// Pool は壊れた接続を自分で捨て、次のクエリで張り直すので、ここではログを出すだけにする
// （girls-side-analysis で、リスナーが無いと落ちることを確かめてある）。
client.on('error', (error) => {
  console.error('pg pool: idle client error (the connection is discarded and re-created on demand):', error)
})

export const db = createDb(client)
