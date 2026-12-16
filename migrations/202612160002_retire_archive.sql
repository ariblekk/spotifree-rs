-- Keep the applied initial migration immutable. Remove only an empty retired archive.
-- Never silently discard data if an older deployment imported records.
DO $$
DECLARE
    archive_table text := 'pocketbase_archive';
    archive_has_data boolean;
BEGIN
    IF to_regclass(archive_table) IS NOT NULL THEN
        EXECUTE format('LOCK TABLE %I IN ACCESS EXCLUSIVE MODE', archive_table);
        EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I)', archive_table) INTO archive_has_data;
        IF archive_has_data THEN
            RAISE EXCEPTION 'Retired archive contains data; back up and review before removal';
        END IF;
        EXECUTE format('DROP TABLE %I', archive_table);
    END IF;
END $$;
