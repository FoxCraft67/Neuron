-- CLI probes (version, quota, `initialize` handshake) were recorded as sub-agents: remove them from the agent graphs.
DELETE FROM thread_subagents
 WHERE source IN ('command', 'process')
   AND prompt IS NULL
   AND status != 'running'
   AND (
        (source = 'process' AND (command LIKE '%--print /quota%' OR command LIKE '%agy% --version'))
     OR (source = 'process'
         AND (command LIKE '%--input-format stream-json%' OR command LIKE '%agy% acp%')
         AND ended_at - started_at < 45000)
     OR (source = 'command'
         AND command LIKE '%control_request%initialize%--input-format stream-json%'
         AND command NOT LIKE '%"type":"user"%')
   );
