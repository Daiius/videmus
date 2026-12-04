import type pg from 'pg'
import { drizzle } from 'drizzle-orm/node-postgres'
import { relations } from './relations'

/**
 * Postgres への接続設定（prd/08-postgres.md §2）。**プールは作らない**（作るのは呼び出し側）。
 *
 * ロールは 2 つ:
 * - **server ロール**（DML のみ）… 常駐の resource-server。`PG_USER` / `PG_PASSWORD`
 * - **管理ロール**（DDL）… マイグレーションとデータ移行だけ。`PG_ADMIN_USER` / `PG_ADMIN_PASSWORD`
 *
 * 🔒 変数名は MySQL の頃（`DB_HOST` / `MYSQL_*`）と衝突させない（§2.2）。切り替えの前に本番の env へ
 * 両方を並べて置き、新旧どちらのイメージが動いても自分の変数を読めるようにするため。
 * ⚠️ libpq 標準の `PGHOST` などは使わない。node-postgres が**暗黙に読む**ので、設定し忘れても
 * 別の値で繋がってしまう。下で user / password を明示し、未設定なら throw する。
 */
export type DbRole = 'server' | 'admin'

const CREDENTIAL_ENV: Record<DbRole, { userEnv: string; passwordEnv: string }> = {
  server: { userEnv: 'PG_USER', passwordEnv: 'PG_PASSWORD' },
  admin: { userEnv: 'PG_ADMIN_USER', passwordEnv: 'PG_ADMIN_PASSWORD' },
}

const required = (env: NodeJS.ProcessEnv, name: string): string => {
  const value = env[name]
  if (!value) throw new Error(`${name} が未設定です（prd/08-postgres.md §2.2）`)
  return value
}

export const connectionConfig = (
  role: DbRole,
  env: NodeJS.ProcessEnv = process.env,
): pg.PoolConfig => {
  const names = CREDENTIAL_ENV[role]
  return {
    host: required(env, 'PG_HOST'),
    port: env.PG_PORT ? Number(env.PG_PORT) : 5432,
    database: required(env, 'PG_DATABASE'),
    user: required(env, names.userEnv),
    password: required(env, names.passwordEnv),
  }
}

/** プールから drizzle を組み立てる（resource-server・migrate・seed・テストが同じ形で使う） */
export const createDb = (client: pg.Pool | pg.Client) => drizzle({ client, relations })

export type Db = ReturnType<typeof createDb>
