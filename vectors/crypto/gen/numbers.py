"""Makes ../numbers.txt with Python's own integers: arithmetic modulo the four primes, mostly at the edges of the limbs.

    python3 numbers.py > ../numbers.txt

modulus a b a+b a-b a*b a^-1 root    root is the power (p + 1) / 4 of a if that squares to a, and otherwise -
any a b a*b mod n                    where a may be from the modulus up
"""
import random

K256_P = 2**256 - 2**32 - 977
K256_N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
P256_P = 2**256 - 2**224 + 2**192 + 2**96 - 1
P256_N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
draw = random.Random('diamondback numbers')
LIMBS = [0, 1, 2, 2**32 - 1, 2**32, 2**63 - 1, 2**63, 2**64 - 2**32, 2**64 - 2, 2**64 - 1]

# Their inverses take over 531 divsteps, which about one number in 200,000 does. They were found by trying numbers at random.
SLOW = {
    'k256.p': [
        0x6ff63e66e03e9e455729f8ded62916c85624debb4be882c88b1efe2553634a06,
        0xc7ec2ba2b3a0cc1da3e69c4e725eb3e58e5474b3f1fc3b4549601fa57b4b9fe1,
        0xdc0de303922c0ba0088ac5d6e720b6964a75dc968106f68ce40c931478d0b51d,
        0xdcc27be1954f72d5eacc4221afec40496fb736ee9d53d39a7a377d910f76e38e,
        0xf7ffffef7ffffffbfffffffffffffdeffb7f7fffffffffbffffffffdfffffdf7,
        0xffffffffffffffff0000000000000000736f36dc69f5f8d58f43746609f95b16,
    ],
    'k256.n': [
        0x19fc9da1151cecc7cea5a8538840494d618c9b16148c4bfabfb8c988798db64a,
        0x549689edf280c057561240e43b9e927b032b9246c803d11ae9cfa7fb606be7e7,
        0x599fd9bb3ea483c5d82f7b643e17346639562a4657b343db750650723d37bcfc,
        0xb24ce9d5e2d7ef57334eb2206e45bfa42fb3399593e4247ffbb32a440649d73b,
        0xb6eda75e59694fefccfee819ff326dcb14dcacd7d22a2ad9d0e300dcdf6b195e,
        0xbffffdfffffffff7ffffd7fffff7ffffff3fdfb7ffffffffeffffffffdffbfff,
    ],
    'p256.p': [
        0x3e6be9ca34865c639b463e344ef990,
        0x2f485972bd966f8391d6db2e888cf2d5eaf9d932e9974dc433238f194495d84d,
        0x382362e43624b92749364b29cb69930fbdadb8955a703d465f8cfa9981347cb2,
        0x56d72f5616618e03285b065e0b18a6e4f5c92265e75ff363d1715a77898fdc56,
        0x86eb36e43a39e2dcf99978afd0bcafe7eb97f86affa2a236a7faf03374f38120,
        0xfe4a6372fb83d1d654759f7fa6f3f093b7fc57ca713ecc3cdd288df1d6e3fb96,
    ],
    'p256.n': [
        0x2e2db2c4597dce3a97b08b01bd99ebef49ee4707e4468806bd7,
        0x4796b312450d96f209bd52cf44b98cc4b5e9d96df0289356218138e080316c22,
        0x753ecfb7f8c88e2ec60edbe1dfab07922641a79a5ee8146783709fb5d7b4d6da,
        0x81281d1b226f1d3d5c7f1d15160ec15f67b15397f94df8f89811ab839287999e,
        0x9ae404355f3f09ac5bc34b1afc9d27e8447b2eea7961c185b1026da99f3c241d,
        0xfaedffdffffffffbffffffffffffffddffffffffffffbfff4ffffffdfffffbff,
    ],
}


def edge(modulus):
    """A number whose limbs are extreme, in plain or in Montgomery form, or that is close to the modulus."""
    kind = draw.randrange(6)
    if kind == 0:
        return draw.randrange(modulus)
    if kind == 1:
        return draw.choice([0, 1, 2, modulus - 1, modulus - 2, modulus // 2, modulus // 2 + 1, 2**256 - modulus])
    if kind == 2:
        return (modulus - draw.randrange(2**draw.randrange(1, 70))) % modulus
    number = sum(draw.choice(LIMBS) << 64 * i for i in range(4))
    if kind == 3:
        number = number * pow(2**256, -1, modulus)
    return number % modulus


def main():
    text = lambda number: f'{number:064x}'
    print('# Made by gen/numbers.py, with Python\'s integers')
    for name, m in [('k256.p', K256_P), ('k256.n', K256_N), ('p256.p', P256_P), ('p256.n', P256_N)]:
        for a, b in [(edge(m), edge(m)) for _ in range(2500)] + [(a, 1) for a in SLOW[name]]:
            root = pow(a, (m + 1) // 4, m)
            print(name, *map(text, [a, b, (a + b) % m, (a - b) % m, a * b % m, pow(a, m - 2, m)]),
                  text(root) if root * root % m == a else '-')
        if name.endswith('n'):
            for _ in range(500):
                a, b = 2**256 - 1 - draw.randrange(2**draw.randrange(1, 257)), edge(m)
                print('any.' + name, *map(text, [a, b, a * b % m, a % m]))


main()
