// MySQL → Postgres のデータ移行（prd/08-postgres.md §6）。一度きり。**既定は dry-run**（入れてみて ROLLBACK）。
//
//   dev   … pnpm db:migrate-from-mysql（MYSQL_HOST に dev の MySQL を渡す）
//   本番  … docker run --rm --network <両方の DB に届く network> --env-file <env> <image> migrate-from-mysql.js
//           docker run … -e MIGRATE_APPLY=1 <image> migrate-from-mysql.js（COMMIT する）
//
// 読む変数: PG_HOST / PG_PORT / PG_DATABASE / PG_ADMIN_USER / PG_ADMIN_PASSWORD（管理ロール）、
//           MYSQL_HOST（無ければ DB_HOST）/ MYSQL_PORT / MYSQL_USER / MYSQL_PASSWORD / MYSQL_DATABASE（読み取り元）
// 🔒 MySQL には書かない。⚠️ 出力に配信 ID を出さない（配信者の身分証）。件数だけを出す。
// ⚠ 後片付け（prd/08 §8.3 の 5）で、このエントリと mysql-migration/ を外す。

import pg from 'pg'

import { connectionConfig } from './db/connection'
import { convert } from './mysql-migration/convert'
import { readMysql } from './mysql-migration/mysql-source'
import { writePostgres } from './mysql-migration/write'

const apply = process.env.MIGRATE_APPLY === '1'
console.log(`migrate-from-mysql: ${apply ? 'apply（COMMIT する）' : 'dry-run（最後に ROLLBACK する）'}`)

const source = await readMysql()
console.log(`MySQL: BroadcastIds ${source.broadcasts.length} 行・Channels ${source.channels.length} 行`)

const converted = convert(source.broadcasts, source.channels)
const { fixes } = converted
console.log(
  `相互参照の直し（§6.3）: current_channel_id が null → ${fixes.nullCurrent} 件・`
  + `自分のチャンネルを指していない → ${fixes.danglingCurrent} 件（⚠ この配信 ID は視聴用 URL が変わる）・`
  + `既定のチャンネルを作った → ${fixes.createdDefaultChannel} 件`,
)

const client = new pg.Client(connectionConfig('admin'))
await client.connect()
try {
  const report = await writePostgres(client, {
    broadcasts: converted.broadcasts,
    channels: converted.channels,
    expected: {
      broadcasts: source.broadcasts.length,
      channels: source.channels.length + fixes.createdDefaultChannel,
    },
    apply,
  })
  switch (report.outcome) {
    case 'committed':
    case 'rolled-back':
      console.log(`Postgres: broadcast_ids ${report.counts.broadcasts} 行・channels ${report.counts.channels} 行（件数の照合: 一致・違反: 0 件）`)
      console.log(report.outcome === 'committed' ? '✅ COMMIT した' : '✅ dry-run: 問題なし（ROLLBACK した。MIGRATE_APPLY=1 で COMMIT する）')
      break
    case 'refused':
      console.error(`中止（何も書いていない）: ${report.reason}`)
      process.exitCode = 1
      break
    case 'failed':
      console.error(`失敗（ROLLBACK した）: ${report.reason}`)
      process.exitCode = 1
      break
  }
} finally {
  await client.end()
}
