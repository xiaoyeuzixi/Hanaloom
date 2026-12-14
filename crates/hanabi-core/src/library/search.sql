-- 只搜索可见会话中的发言，内部工作指令不作为用户消息展示。
WITH visible AS MATERIALIZED (
    SELECT s.value->>'id' AS id,s.value->>'projectId' AS project
    FROM app_state a,json_each(a.payload,'$.sessions') s
    WHERE (:sessions IS NULL OR s.value->>'id' IN (SELECT value FROM json_each(:sessions)))
      AND (coalesce(s.value->>'archived',0) OR s.value->>'projectId' IN (
           SELECT value->>'id' FROM json_each(a.payload,'$.archivedProjects'))) = :archived
), found AS (
    SELECT e.sequence,e.session_id,e.text AS body,
           CASE WHEN e.role='assistant' THEN coalesce(r.payload->>'$.member.name','Agent')
                WHEN o.sequence IS NOT NULL THEN '外部 MCP' ELSE '你' END AS speaker,
           CASE WHEN e.role='assistant' THEN r.payload->>'$.member.runtime' END AS runtime,
           instr(lower(e.text),lower(:query)) AS pos,length(:query) AS n
    FROM visible v JOIN chat_entries e ON e.session_id=v.id
    LEFT JOIN chat_runs r ON r.id=e.run_id AND r.session_id=v.id
    LEFT JOIN mcp_message_origins o ON o.sequence=e.sequence
    WHERE e.sequence<:before AND (NOT :external OR r.payload->>'projectId'=v.project)
)
SELECT sequence,session_id,speaker,runtime,
       CASE WHEN pos>33 THEN '…' ELSE '' END || substr(body,max(1,pos-32),min(32,pos-1)),
       substr(body,pos,n),
       substr(body,pos+n,56) || CASE WHEN length(body)>=pos+n+56 THEN '…' ELSE '' END
FROM found WHERE pos>0 ORDER BY sequence DESC LIMIT :limit
