CREATE TABLE user_plugin_order (
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    handle     TEXT NOT NULL,
    "position" INTEGER NOT NULL,
    PRIMARY KEY (user_id, handle)
);

INSERT INTO user_plugin_order (user_id, handle, "position")
SELECT user_id, handle, "position" FROM user_plugins;
