DROP INDEX blind_signatures_mint_quote_id;

ALTER TABLE blind_signatures DROP COLUMN mint_quote_id;

DROP TABLE lightning_cursor;

DROP TABLE mint_quotes;

DROP DOMAIN bolt11;
