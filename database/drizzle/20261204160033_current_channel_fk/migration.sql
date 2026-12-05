-- 現在のチャンネルの外部キー（prd/08-postgres.md §4）。drizzle は DEFERRABLE を書けないので、手書きで足す（schema.ts には書かない）。
-- (id, current_channel_id) → channels (broadcast_id, id): 現在のチャンネルは、必ず自分のチャンネルを指す。
-- DEFERRABLE INITIALLY DEFERRED: 検査はコミットのとき。配信 ID とチャンネルは互いを参照するので、同じトランザクションで入れる。
-- ON DELETE NO ACTION: 選択中のチャンネルは消せない（RESTRICT は遅延できないので使わない）。
--   配信 ID ごと消すとき（channels は cascade で消える）は、参照する側の行も消えるので違反にならない。
ALTER TABLE "broadcast_ids" ADD CONSTRAINT "broadcast_ids_current_channel_fk"
  FOREIGN KEY ("id", "current_channel_id") REFERENCES "channels" ("broadcast_id", "id")
  ON DELETE NO ACTION ON UPDATE NO ACTION
  DEFERRABLE INITIALLY DEFERRED;
