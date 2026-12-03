-- Latest live task plan / steps reported by the agent for this chat (JSON array of PlanTask).
ALTER TABLE threads ADD COLUMN task_plan_json TEXT;
