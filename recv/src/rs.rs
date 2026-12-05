//! Reed-Solomon sur GF(256) (polynôme 0x11d, générateur 2, racines α^0…α^(nsym-1)),
//! compatible avec rsEncode de sender/codec.js. Polynômes : degré fort en tête.

pub struct Gf {
    exp: [u8; 512],
    log: [u8; 256],
}

impl Gf {
    pub fn new() -> Gf {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        for i in 0..255 {
            exp[i] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11d;
            }
        }
        for i in 255..512 {
            exp[i] = exp[i - 255];
        }
        Gf { exp, log }
    }
    #[inline]
    pub fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            self.exp[self.log[a as usize] as usize + self.log[b as usize] as usize]
        }
    }
    #[inline]
    fn div(&self, a: u8, b: u8) -> u8 {
        if a == 0 {
            0
        } else {
            self.exp[(self.log[a as usize] as usize + 255 - self.log[b as usize] as usize) % 255]
        }
    }
    #[inline]
    fn pow(&self, a: u8, n: i32) -> u8 {
        self.exp[((self.log[a as usize] as i32 * n).rem_euclid(255)) as usize]
    }
    #[inline]
    fn inv(&self, a: u8) -> u8 {
        self.exp[255 - self.log[a as usize] as usize]
    }
    fn eval(&self, p: &[u8], x: u8) -> u8 {
        let mut y = p[0];
        for &c in &p[1..] {
            y = self.mul(y, x) ^ c;
        }
        y
    }
    fn scale(&self, p: &[u8], x: u8) -> Vec<u8> {
        p.iter().map(|&c| self.mul(c, x)).collect()
    }
    fn add(p: &[u8], q: &[u8]) -> Vec<u8> {
        let n = p.len().max(q.len());
        let mut r = vec![0u8; n];
        for (i, &c) in p.iter().enumerate() {
            r[i + n - p.len()] = c;
        }
        for (i, &c) in q.iter().enumerate() {
            r[i + n - q.len()] ^= c;
        }
        r
    }
    fn pmul(&self, p: &[u8], q: &[u8]) -> Vec<u8> {
        let mut r = vec![0u8; p.len() + q.len() - 1];
        for (j, &b) in q.iter().enumerate() {
            for (i, &a) in p.iter().enumerate() {
                r[i + j] ^= self.mul(a, b);
            }
        }
        r
    }

    /// Corrige msg (mot de code complet, n octets) sur place. Rend le nombre
    /// d'octets corrigés, ou None si le mot est irrécupérable.
    pub fn correct(&self, msg: &mut [u8], nsym: usize) -> Option<usize> {
        if nsym == 0 {
            return Some(0);
        }
        // Syndromes, précédés d'un 0 (convention de reedsolo).
        let mut synd = vec![0u8; nsym + 1];
        let mut any = false;
        for i in 0..nsym {
            synd[i + 1] = self.eval(msg, self.exp[i]);
            any |= synd[i + 1] != 0;
        }
        if !any {
            return Some(0);
        }
        // Berlekamp-Massey.
        let mut err_loc = vec![1u8];
        let mut old_loc = vec![1u8];
        for i in 0..nsym {
            let k = i + 1;
            let mut delta = synd[k];
            for j in 1..err_loc.len() {
                delta ^= self.mul(err_loc[err_loc.len() - 1 - j], synd[k - j]);
            }
            old_loc.push(0);
            if delta != 0 {
                if old_loc.len() > err_loc.len() {
                    let new_loc = self.scale(&old_loc, delta);
                    old_loc = self.scale(&err_loc, self.inv(delta));
                    err_loc = new_loc;
                }
                err_loc = Gf::add(&err_loc, &self.scale(&old_loc, delta));
            }
        }
        while err_loc.len() > 1 && err_loc[0] == 0 {
            err_loc.remove(0);
        }
        let errs = err_loc.len() - 1;
        if errs * 2 > nsym {
            return None;
        }
        // Chien : positions des erreurs.
        let rev: Vec<u8> = err_loc.iter().rev().cloned().collect();
        let n = msg.len();
        let mut err_pos = Vec::with_capacity(errs);
        for i in 0..n {
            if self.eval(&rev, self.exp[i % 255]) == 0 {
                err_pos.push(n - 1 - i);
            }
        }
        if err_pos.len() != errs {
            return None;
        }
        // Forney.
        let coef_pos: Vec<usize> = err_pos.iter().map(|&p| n - 1 - p).collect();
        let mut e_loc = vec![1u8];
        for &cp in &coef_pos {
            e_loc = self.pmul(&e_loc, &[self.pow(2, cp as i32), 1]);
        }
        // Évaluateur : (synd inversé × e_loc) mod x^(errs+1).
        let sr: Vec<u8> = synd.iter().rev().cloned().collect();
        let prod = self.pmul(&sr, &e_loc);
        let keep = e_loc.len();
        let mut err_eval: Vec<u8> = prod[prod.len().saturating_sub(keep)..].to_vec();
        err_eval.reverse();
        let x: Vec<u8> = coef_pos.iter().map(|&cp| self.pow(2, cp as i32)).collect();
        for (i, &xi) in x.iter().enumerate() {
            let xi_inv = self.inv(xi);
            let mut prime = 1u8;
            for (j, &xj) in x.iter().enumerate() {
                if j != i {
                    prime = self.mul(prime, 1 ^ self.mul(xi_inv, xj));
                }
            }
            if prime == 0 {
                return None;
            }
            let ev: Vec<u8> = err_eval.iter().rev().cloned().collect();
            let y = self.mul(xi, self.eval(&ev, xi_inv));
            msg[err_pos[i]] ^= self.div(y, prime);
        }
        // Vérification : syndromes nuls après correction.
        for i in 0..nsym {
            if self.eval(msg, self.exp[i]) != 0 {
                return None;
            }
        }
        Some(errs)
    }

    /// Codage systématique (pour les tests) : rend la parité de msg.
    pub fn encode(&self, msg: &[u8], nsym: usize) -> Vec<u8> {
        let mut g = vec![1u8];
        for i in 0..nsym {
            g = self.pmul(&g, &[1, self.exp[i]]);
        }
        let mut par = vec![0u8; nsym];
        for &m in msg {
            let f = m ^ par[0];
            par.remove(0);
            par.push(0);
            for j in 0..nsym {
                par[j] ^= self.mul(g[j + 1], f);
            }
        }
        par
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrige_jusqu_a_nsym_sur_2() {
        let gf = Gf::new();
        let nsym = 16;
        let msg: Vec<u8> = (0..200u32).map(|i| (i * 37 + 11) as u8).collect();
        let mut cw = msg.clone();
        cw.extend(gf.encode(&msg, nsym));
        for nerr in 0..=8usize {
            let mut bad = cw.clone();
            for e in 0..nerr {
                bad[(e * 29 + 3) % cw.len()] ^= (e as u8).wrapping_mul(53) | 1;
            }
            assert_eq!(gf.correct(&mut bad, nsym), Some(nerr), "{nerr} erreurs");
            assert_eq!(bad, cw);
        }
        let mut bad = cw.clone();
        for e in 0..9 {
            bad[e * 7] ^= 0x5a;
        }
        assert!(gf.correct(&mut bad, nsym).is_none() || bad != cw);
    }
}
