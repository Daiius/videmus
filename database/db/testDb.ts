import { migrate } from 'drizzle-orm/node-postgres/migrator'
import pg from 'pg'

import { connectionConfig, createDb } from './connection'
import { provision } from './provision'

/**
 * テスト用の DATABASE（`<PG_DATABASE>_test_<pid>`）を、本番と同じ手順で作る（prd/08-postgres.md §8.2）:
 *   1. superuser で provision（DATABASE・ロール・権限）
 *   2. 管理ロールで drizzle/ のマイグレーションを当てる（push ではなく、本番に流す SQL そのもの）
 *   3. テスト本体は server ロール（DML のみ）で動く。権限の付け忘れもここで捕まる
 *
 * 呼んだあとの `process.env.PG_DATABASE` はテスト用の DATABASE を指す。`db/index` はこのあとで import する
 * （import のときに env を読むため）。
 */
const env = process.env

const requireEnv = () => {
  const missing = [
    'PG_HOST', 'PG_DATABASE', 'PG_SUPERUSER', 'PG_SUPERUSER_PASSWORD',
    'PG_ADMIN_USER', 'PG_ADMIN_PASSWORD', 'PG_USER', 'PG_PASSWORD',
  ].filter((name) => !env[name])
  if (missing.length > 0) {
    throw new Error(
      `テスト用の DB の env が足りない（${missing.join(' / ')}）。`
      + ' 開発環境では database-preparation のコンテナで、CI では postgres の service に対して流す',
    )
  }
}

const superuserConfig = () => ({
  host: env.PG_HOST,
  port: env.PG_PORT ? Number(env.PG_PORT) : 5432,
  user: env.PG_SUPERUSER,
  password: env.PG_SUPERUSER_PASSWORD,
})

const withSuperuser = async (f: (client: pg.Client) => Promise<void>) => {
  const client = new pg.Client({ ...superuserConfig(), database: env.PG_SUPERUSER_DATABASE ?? 'postgres' })
  await client.connect()
  try {
    await f(client)
  } finally {
    await client.end()
  }
}

/** テスト用の DATABASE を作り直し、マイグレーションを当てる。戻り値は後片付け（DATABASE を消す） */
export const setupTestDb = async (): Promise<() => Promise<void>> => {
  requireEnv()
  const database = `${env.PG_DATABASE}_test_${process.pid}`
  const drop = () => withSuperuser(async (client) => {
    await client.query(`drop database if exists ${pg.escapeIdentifier(database)} with (force)`)
  })

  await drop()
  await withSuperuser(async (client) => {
    await provision(
      client,
      (name) => new pg.Client({ ...superuserConfig(), database: name }),
      {
        database,
        admin: { user: env.PG_ADMIN_USER!, password: env.PG_ADMIN_PASSWORD! },
        server: { user: env.PG_USER!, password: env.PG_PASSWORD! },
      },
      { log: () => {} },
    )
  })

  env.PG_DATABASE = database
  const admin = new pg.Pool({ ...connectionConfig('admin'), max: 1 })
  try {
    await migrate(createDb(admin), { migrationsFolder: new URL('../drizzle', import.meta.url).pathname })
  } finally {
    await admin.end()
  }
  return drop
}
