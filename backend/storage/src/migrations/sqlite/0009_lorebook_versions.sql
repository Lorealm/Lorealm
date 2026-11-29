INSERT INTO lorebook_versions (id, lorebook_id, version_num, snapshot)
SELECT
    l.current_version_id,
    l.id,
    1,
    json_object(
        'id', CAST(l.id AS TEXT),
        'owner_id', CAST(l.owner_id AS TEXT),
        'current_version_id', CAST(l.current_version_id AS TEXT),
        'name', l.name,
        'description', l.description,
        'config_yaml', l.config_yaml,
        'schema_version', l.schema_version,
        'created_at', l.created_at,
        'updated_at', l.updated_at,
        'entries', json((
            SELECT json_group_array(json_object(
                'id', CAST(e.id AS TEXT),
                'lorebook_id', CAST(e.lorebook_id AS TEXT),
                'entry_id', e.entry_id,
                'source', e.source
            ))
            FROM (
                SELECT * FROM lorebook_entries
                WHERE lorebook_id = l.id
                ORDER BY entry_id
            ) e
        ))
    )
FROM lorebooks l
WHERE NOT EXISTS (SELECT 1 FROM lorebook_versions v WHERE v.lorebook_id = l.id);
