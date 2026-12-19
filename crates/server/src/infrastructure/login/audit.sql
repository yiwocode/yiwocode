-- Apply the continuation key before each limit. The merge sorts at most 9 * 64
-- rows. A source number breaks ties even across independent event ID spaces.
WITH history(recorded_at,event_id,source,request_id,server_id,user_id,device_id,
             client,action,owner_id,login_id,outcome,reason) AS (
    SELECT * FROM (
        SELECT unixepoch(recorded_at),unhex(event_id),1,unhex(request_id),server_id,NULL,NULL,
               NULL,action,created_user_id,NULL,result,reason
        FROM bootstrap_audit
        WHERE (unixepoch(recorded_at),unhex(event_id),1) < (?1,?2,?3)
        ORDER BY unixepoch(recorded_at) DESC,unhex(event_id) DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,2,request_id,server_id,user_id,device_id,
               client,action,user_id,NULL,outcome,reason
        FROM password_audit
        WHERE (recorded_at,event_id,2) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,3,request_id,server_id,user_id,device_id,
               client,action,user_id,NULL,outcome,reason
        FROM step_up_audit
        WHERE (recorded_at,event_id,3) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,4,request_id,server_id,user_id,device_id,
               client,action,user_id,NULL,outcome,reason
        FROM mfa_audit
        WHERE (recorded_at,event_id,4) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,5,request_id,server_id,user_id,device_id,
               client,action,user_id,login_id,outcome,reason
        FROM device_audit
        WHERE (recorded_at,event_id,5) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,6,request_id,server_id,user_id,device_id,
               client,action,owner_id,login_id,outcome,reason
        FROM device_management_audit
        WHERE (recorded_at,event_id,6) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,7,request_id,server_id,user_id,device_id,
               client,action,NULL,NULL,outcome,reason
        FROM audit_queries
        WHERE (recorded_at,event_id,7) < (?1,?2,?3) AND rowid <= ?4
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,8,request_id,server_id,NULL,NULL,
               NULL,action,user_id,NULL,outcome,reason
        FROM recovery_audit
        WHERE (recorded_at,event_id,8) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
    UNION ALL SELECT * FROM (
        SELECT recorded_at,event_id,9,request_id,server_id,user_id,device_id,
               client,action,target_id,NULL,outcome,reason
        FROM account_audit
        WHERE (recorded_at,event_id,9) < (?1,?2,?3)
        ORDER BY recorded_at DESC,event_id DESC LIMIT 64
    )
)
SELECT * FROM history ORDER BY recorded_at DESC,event_id DESC,source DESC LIMIT 64
