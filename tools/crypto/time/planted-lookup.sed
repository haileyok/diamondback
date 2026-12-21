# Signing reads one entry of the table, at a place that a digit of the secret says: "touches other memory at".
s/look_up(row, size | is_zero & 1)/row[(size | is_zero \& 1) as usize - 1]/
