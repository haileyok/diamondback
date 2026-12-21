# Signing skips an addition where a digit of the secret is 0: "goes elsewhere after".
s/G::select(is_zero, &sum, &sum.add_affine(&entry))/if is_zero != 0 { sum } else { sum.add_affine(\&entry) }/
