import pg from 'pg'

/**
 * DATABASE とロールの用意（prd/08-postgres.md §2.1）。**superuser で流す。冪等**。
 *
 * 使う場所は 3 つで、同じこの関数を通す（dev・テスト・本番で手順がずれないように）:
 * - dev … compose の database-preparation（`pnpm db:provision`。`provision.ts`）
 * - テスト … `db/testDb.ts`（実行ごとの DATABASE に対して）
 * - 本番 … resource-server のイメージ同梱の `provision.js` を、所有者が superuser の資格情報で使い捨てコンテナとして流す
 *
 * 作るもの:
 * - **管理ロール**（LOGIN のみ。DATABASE の所有者になり、マイグレーションの DDL を流す）
 * - **server ロール**（LOGIN のみ。DML だけ。表を作る権限は渡さない）
 * - **DATABASE**（所有者は管理ロール・`C.UTF-8`（builtin）。§2）
 * - `CONNECT` は自分の 2 ロールにだけ（`PUBLIC` から外す）。同居先の別プロジェクトのロールから繋がらないように
 * - 管理ロールが今後作る表への server ロールの DML 権限（default privileges）。
 *   新しい表を足すたびに GRANT する必要が無くなる
 *
 * 既にあるものは作り直さない。パスワードは渡された値に合わせ直す（env と DB の食い違いを残さない）。
 * DATABASE が既にあって locale が違うときは**直さずに警告だけ出す**（作り直しはデータを消すので人が判断する）。
 */
export type ProvisionTarget = {
  database: string
  admin: { user: string; password: string }
  server: { user: string; password: string }
}

export type ProvisionOptions = {
  /** true なら何も変えず、現状を表示するだけ */
  check?: boolean
  log?: (line: string) => void
}

const ident = (name: string) => pg.escapeIdentifier(name)
const literal = (value: string) => pg.escapeLiteral(value)

/**
 * パスワードを含む文をサーバーのログに残さない（このセッションだけ。設定には superuser が要る）。
 * 失敗したときも文と CONTEXT を出さない。
 */
const silenceStatementLog = async (client: pg.Client) => {
  await client.query(`
    set log_statement = 'none';
    set log_min_duration_statement = -1;
    set log_min_error_statement = 'panic';
    set log_error_verbosity = 'terse';
  `)
}

/** ロールの有無。superuser なら throw する（属性を付け直すと superuser を外してしまうため） */
const roleExists = async (client: pg.Client, role: string) => {
  const r = await client.query<{ rolsuper: boolean }>(
    'select rolsuper from pg_roles where rolname = $1',
    [role],
  )
  if (r.rows[0]?.rolsuper) {
    throw new Error(`${role} は superuser。アプリのロールには別の名前を使う（prd/08-postgres.md §2）`)
  }
  return r.rowCount === 1
}

/**
 * `superuser` は保守用の DATABASE（`postgres` など）に繋いだ superuser の接続。
 * `connectTo` は、用意した DATABASE へ同じ superuser で繋ぐ接続を作る（schema の権限を付けるため）。
 */
export const provision = async (
  superuser: pg.Client,
  connectTo: (database: string) => pg.Client,
  target: ProvisionTarget,
  { check = false, log = console.log }: ProvisionOptions = {},
) => {
  const { database, admin, server } = target
  if (admin.user === server.user) {
    throw new Error('管理ロールと server ロールは別の名前にする（prd/08-postgres.md §2）')
  }
  await silenceStatementLog(superuser)

  // --- ロール ---
  for (const { user, password } of [admin, server]) {
    const exists = await roleExists(superuser, user)
    log(`role ${user}: ${exists ? 'あり' : '無し'}`)
    if (check) continue
    // superuser・DB の作成・ロールの作成は持たせない。LOGIN だけ
    const attrs = 'login nosuperuser nocreatedb nocreaterole noinherit nobypassrls'
    if (exists) {
      await superuser.query(`alter role ${ident(user)} with ${attrs} password ${literal(password)}`)
    } else {
      await superuser.query(`create role ${ident(user)} with ${attrs} password ${literal(password)}`)
    }
  }

  // --- DATABASE ---
  const db = await superuser.query<{ owner: string; provider: string; locale: string | null }>(
    `select pg_get_userbyid(datdba) as owner, datlocprovider as provider, datlocale as locale
       from pg_database where datname = $1`,
    [database],
  )
  if (db.rowCount === 0) {
    log(`database ${database}: 無し`)
    if (!check) {
      // CREATE DATABASE はトランザクションの中で流せない（ここでは自動コミットなので問題ない）
      await superuser.query(
        `create database ${ident(database)} with owner ${ident(admin.user)} template template0
           encoding 'UTF8' locale_provider builtin builtin_locale 'C.UTF-8'`,
      )
    }
  } else {
    const { owner, provider, locale } = db.rows[0]!
    log(`database ${database}: あり（所有者 ${owner}・locale ${provider === 'b' ? 'builtin' : provider} ${locale ?? '-'}）`)
    if (provider !== 'b' || locale !== 'C.UTF-8') {
      log(`⚠️ locale が C.UTF-8（builtin）ではない。並べ替えの順序が変わりうる（prd/08 §2）。作り直すかは人が判断する`)
    }
    if (!check && owner !== admin.user) {
      await superuser.query(`alter database ${ident(database)} owner to ${ident(admin.user)}`)
    }
  }
  if (check) return

  await superuser.query(`revoke all on database ${ident(database)} from public`)
  await superuser.query(
    `grant connect on database ${ident(database)} to ${ident(admin.user)}, ${ident(server.user)}`,
  )

  // --- schema と表の権限（用意した DATABASE の中で） ---
  const inner = connectTo(database)
  await inner.connect()
  try {
    await silenceStatementLog(inner)
    // Postgres 15 以降、public schema の所有者は pg_database_owner（＝管理ロール）で、
    // PUBLIC に CREATE は無い。server ロールには USAGE だけを渡す
    await inner.query(`grant usage on schema public to ${ident(server.user)}`)
    await inner.query(
      `alter default privileges for role ${ident(admin.user)} in schema public
         grant select, insert, update, delete on tables to ${ident(server.user)}`,
    )
    await inner.query(
      `alter default privileges for role ${ident(admin.user)} in schema public
         grant usage, select on sequences to ${ident(server.user)}`,
    )
    // マイグレーションの後に流したときのために、既にある表にも付ける（冪等）
    await inner.query(
      `grant select, insert, update, delete on all tables in schema public to ${ident(server.user)}`,
    )
  } finally {
    await inner.end()
  }
  log('provision: 完了')
}
