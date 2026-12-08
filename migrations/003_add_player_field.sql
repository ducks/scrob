-- Add player field to track which application/device submitted the scrobble
ALTER TABLE scrobs ADD COLUMN player TEXT;

-- Create index for querying by player
CREATE INDEX IF NOT EXISTS idx_scrobs_player ON scrobs(player) WHERE player IS NOT NULL;
