CREATE TABLE "broadcast_ids" (
	"id" varchar(36) PRIMARY KEY,
	"is_available" boolean NOT NULL,
	"current_channel_id" varchar(21) NOT NULL
);
--> statement-breakpoint
CREATE TABLE "channels" (
	"id" varchar(21) PRIMARY KEY,
	"broadcast_id" varchar(36) NOT NULL,
	"name" varchar(256) DEFAULT 'チャンネル名' NOT NULL,
	"description" varchar(1024) DEFAULT '' NOT NULL,
	"created_time" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "channels_broadcast_id_id_key" UNIQUE("broadcast_id","id")
);
--> statement-breakpoint
ALTER TABLE "channels" ADD CONSTRAINT "channels_broadcast_id_broadcast_ids_id_fkey" FOREIGN KEY ("broadcast_id") REFERENCES "broadcast_ids"("id") ON DELETE CASCADE ON UPDATE CASCADE;