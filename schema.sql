-- The tables of Laravel's migrations that the application uses. A database of the PHP version has them.
create table if not exists "users" ("id" integer primary key autoincrement not null, "name" varchar not null, "email" varchar not null, "email_verified_at" datetime, "password" varchar not null, "remember_token" varchar, "created_at" datetime, "updated_at" datetime);
create unique index if not exists "users_email_unique" on "users" ("email");
create table if not exists "sessions" ("id" varchar not null, "user_id" integer, "ip_address" varchar, "user_agent" text, "payload" text not null, "last_activity" integer not null, primary key ("id"));
create index if not exists "sessions_user_id_index" on "sessions" ("user_id");
create index if not exists "sessions_last_activity_index" on "sessions" ("last_activity");
create table if not exists "chirps" ("id" integer primary key autoincrement not null, "user_id" integer not null, "message" varchar not null, "created_at" datetime, "updated_at" datetime, foreign key("user_id") references "users"("id") on delete cascade);
