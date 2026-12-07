CREATE TABLE planned_meals_new(
 id TEXT PRIMARY KEY,
 recipe_revision_id TEXT REFERENCES recipe_revisions(id),
 custom_title TEXT,
 day TEXT NOT NULL,
 meal TEXT NOT NULL CHECK(length(trim(meal)) BETWEEN 1 AND 12 AND instr(meal,'|')=0),
 servings INTEGER NOT NULL CHECK(servings BETWEEN 1 AND 12),
 sort_order INTEGER NOT NULL,
 version INTEGER NOT NULL DEFAULT 1,
 removed INTEGER NOT NULL DEFAULT 0 CHECK(removed IN (0,1)),
 cooking_session_id TEXT REFERENCES cooking_sessions(id),
 CHECK((recipe_revision_id IS NOT NULL AND custom_title IS NULL) OR
       (recipe_revision_id IS NULL AND custom_title IS NOT NULL AND length(trim(custom_title)) BETWEEN 1 AND 120))
);
INSERT INTO planned_meals_new(rowid,id,recipe_revision_id,custom_title,day,meal,servings,sort_order,version,removed,cooking_session_id)
SELECT rowid,id,recipe_revision_id,custom_title,day,meal,servings,sort_order,version,removed,cooking_session_id FROM planned_meals;
DROP TABLE planned_meals;
ALTER TABLE planned_meals_new RENAME TO planned_meals;
CREATE INDEX planned_meal_date ON planned_meals(day,meal,sort_order);
