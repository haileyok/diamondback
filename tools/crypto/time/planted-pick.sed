# Sharing a secret branches on which multiple it takes: "goes elsewhere after".
s/found = G::select(equal_mask(index, size), multiple, &found);/if index == size { found = *multiple; }/
