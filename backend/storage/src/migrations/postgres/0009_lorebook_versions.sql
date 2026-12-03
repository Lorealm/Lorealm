INSERT INTO lorebook_versions (id, lorebook_id, version_num, snapshot)
SELECT
    l.current_version_id,
    l.id,
    1,
    jsonb_build_object(
        'id', l.id::text,
        'owner_id', l.owner_id::text,
        'current_version_id', l.current_version_id::text,
        'name', l.name,
        'description', l.description,
        'config_yaml', l.config_yaml,
        'schema_version', l.schema_version,
        'created_at', l.created_at,
        'updated_at', l.updated_at,
        'entries', COALESCE(
            (
                SELECT jsonb_agg(
                    jsonb_build_object(
                        'id', e.id::text,
                        'lorebook_id', e.lorebook_id::text,
                        'entry_id', e.entry_id,
                        'source', e.source
                    )
                    ORDER BY e.entry_id
                )
                FROM lorebook_entries e
                WHERE e.lorebook_id = l.id
            ),
            '[]'::jsonb
        )
    )
FROM lorebooks l
WHERE NOT EXISTS (SELECT 1 FROM lorebook_versions v WHERE v.lorebook_id = l.id);
