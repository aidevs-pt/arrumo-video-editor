-- The media limits have no ceiling: the creator decides how much the agent may order.
CREATE TABLE media_order_limits_new (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  max_media INTEGER CHECK (max_media >= 0),
  max_clips INTEGER CHECK (max_clips >= 0)
);

INSERT INTO media_order_limits_new (id, max_media, max_clips)
SELECT id, max_media, max_clips FROM media_order_limits;

DROP TABLE media_order_limits;

ALTER TABLE media_order_limits_new RENAME TO media_order_limits;

PRAGMA user_version = 79;
