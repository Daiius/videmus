import { defineConfig } from 'drizzle-kit'

/**
 * drizzle-kit の設定（Postgres。prd/08-postgres.md）。
 *
 * - `db:generate` … schema.ts の差分から drizzle/ に世代のフォルダを作る（DB に繋がない）
 * - 適用は `db:migrate`（migrate.ts。管理ロール）
 * - ⚠️ `drizzle-kit push` は使わない。遅延の外部キー（手書きのマイグレーション）を消してしまう（§4）
 */
export default defineConfig({
  dialect: 'postgresql',
  schema: './db/schema.ts',
  out: './drizzle',
})
