import { type BuildOptions, build } from 'esbuild'

const common: BuildOptions = {
  platform: 'node',
  format: 'esm',
  bundle: true,
  target: 'node20',
  resolveExtensions: ['.ts', '.js'],
  external: ['tty'],
  banner: {
    js: `
      import { createRequire } from "module";
      import __url from "url";
      const require = createRequire(import.meta.url);
      const __filename = __url.fileURLToPath(import.meta.url);
      const __dirname = __url.fileURLToPath(new URL(".", import.meta.url));
    `,
  }
}

await Promise.all([
  build({
    ...common,
    entryPoints: ['./src/server.ts'],
    outfile: './dist/server.js',
  }),
  // DB のマイグレーションと、DATABASE・ロールの用意（prd/08-postgres.md §2.1・§5）。
  // 本番イメージに別エントリとして同梱し、所有者が使い捨てコンテナで明示的に流す（起動時には当てない）。
  // ⚠️ database/drizzle/*/migration.sql は migrator が実行時に fs で読むので、このバンドルには入らない。イメージ側で COPY する
  build({
    ...common,
    entryPoints: ['../database/migrate.ts'],
    outfile: './dist/migrate.js',
  }),
  build({
    ...common,
    entryPoints: ['../database/provision.ts'],
    outfile: './dist/provision.js',
  }),
  // MySQL → Postgres のデータ移行（prd/08-postgres.md §6）。一度きり。既定 dry-run。
  // ⚠ 後片付け（prd/08 §8.3 の 5）で外す
  build({
    ...common,
    entryPoints: ['../database/migrate-from-mysql.ts'],
    outfile: './dist/migrate-from-mysql.js',
  }),
])
