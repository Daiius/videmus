// DATABASE とロールを用意する（prd/08-postgres.md §2.1）。**superuser で流す。冪等**。
//
//   dev   … pnpm db:provision            （--check で現状を表示するだけ）
//   本番  … docker run --rm --network <DB に届く network> --env-file <superuser 用の env> <image> provision.js [--check]
//
// 読む変数:
//   PG_HOST / PG_PORT                       接続先
//   PG_SUPERUSER / PG_SUPERUSER_PASSWORD    superuser（この操作だけに使う。常駐の server の env には置かない）
//   PG_SUPERUSER_DATABASE                   superuser が繋ぐ保守用の DATABASE（既定 postgres）
//   PG_DATABASE                             用意する DATABASE
//   PG_ADMIN_USER / PG_ADMIN_PASSWORD       管理ロール
//   PG_USER / PG_PASSWORD                   server ロール

import pg from 'pg'

import { provision } from './db/provision'

const required = (name: string): string => {
  const value = process.env[name]
  if (!value) {
    console.error(`${name} が未設定です（prd/08-postgres.md §2.2）`)
    process.exit(1)
  }
  return value
}

const host = required('PG_HOST')
const port = process.env.PG_PORT ? Number(process.env.PG_PORT) : 5432
const superuserConfig = {
  host,
  port,
  user: required('PG_SUPERUSER'),
  password: required('PG_SUPERUSER_PASSWORD'),
}
const check = process.argv.includes('--check')

const superuser = new pg.Client({
  ...superuserConfig,
  database: process.env.PG_SUPERUSER_DATABASE ?? 'postgres',
})
await superuser.connect()
try {
  await provision(
    superuser,
    (database) => new pg.Client({ ...superuserConfig, database }),
    {
      database: required('PG_DATABASE'),
      admin: { user: required('PG_ADMIN_USER'), password: required('PG_ADMIN_PASSWORD') },
      server: { user: required('PG_USER'), password: required('PG_PASSWORD') },
    },
    { check },
  )
} catch (err) {
  console.error(err)
  process.exitCode = 1
} finally {
  await superuser.end()
}
