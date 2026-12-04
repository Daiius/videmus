// drizzle/ のマイグレーション（migration.sql）を順に適用する（prd/08-postgres.md §5）。
//
// drizzle.__drizzle_migrations に未記録のものだけを流す（判定は名前。drizzle-orm/node-postgres の migrator に従う）。
// 🔒 **管理ロール（DDL）で実行する**（`PG_ADMIN_USER` / `PG_ADMIN_PASSWORD`）。常駐の resource-server のロールには DDL の権限が無い。
// ⭐ Postgres は DDL もトランザクションに入るので、途中で失敗したら丸ごと戻る。
// ⚠️ `drizzle-kit push` は使わない。遅延の外部キー（手書きのマイグレーション）を消してしまう（prd/08 §4）。
//
//   dev   … compose の database-preparation（pnpm db:migrate）
//   本番  … resource-server のイメージ同梱の migrate.js を使い捨てコンテナで（MIGRATIONS_DIR はイメージの中の drizzle/）

import { migrate } from 'drizzle-orm/node-postgres/migrator'
import pg from 'pg'

import { connectionConfig, createDb } from './db/connection'

const client = new pg.Pool({ ...connectionConfig('admin'), max: 1 })

try {
  await migrate(createDb(client), { migrationsFolder: process.env.MIGRATIONS_DIR ?? './drizzle' })
  console.log('migrations applied (up to date)')
} catch (err) {
  // ⚠️ err.message だけを出さない。DrizzleQueryError の message は「Failed query: <SQL>」で、
  // 本当の理由（権限不足・型の不整合など）は cause に連なっている。Error ごと渡すと cause まで出る。
  console.error(err)
  process.exitCode = 1
} finally {
  await client.end()
}
