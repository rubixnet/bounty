-- Serialize cleanup with writers and partition creation. Existing partitions
-- are included in the foreign keys, and new ones inherit them.
LOCK TABLE devices IN SHARE ROW EXCLUSIVE MODE;
LOCK TABLE ONLY anchors, ONLY work_buckets, ONLY activity_rollups, ONLY timeline_marks
    IN ACCESS EXCLUSIVE MODE;

DELETE FROM anchors a WHERE NOT EXISTS (SELECT FROM devices d WHERE d.id = a.device_id);
DELETE FROM work_buckets b WHERE NOT EXISTS (SELECT FROM devices d WHERE d.id = b.device_id);
DELETE FROM activity_rollups r WHERE NOT EXISTS (SELECT FROM devices d WHERE d.id = r.device_id);
DELETE FROM timeline_marks m WHERE NOT EXISTS (SELECT FROM devices d WHERE d.id = m.device_id);

ALTER TABLE anchors ADD FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE CASCADE;
ALTER TABLE work_buckets ADD FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE CASCADE;
ALTER TABLE activity_rollups ADD FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE CASCADE;
ALTER TABLE timeline_marks ADD FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE CASCADE;
