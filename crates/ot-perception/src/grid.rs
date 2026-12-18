//! Регулярна 2D-сітка.

#[derive(Clone, Debug)]
pub struct Grid<T> {
    pub x0: f64,
    pub y0: f64,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    pub data: Vec<T>,
}

impl<T: Clone> Grid<T> {
    pub fn new(x0: f64, y0: f64, cell: f64, nx: usize, ny: usize, fill: T) -> Self {
        Self {
            x0,
            y0,
            cell,
            nx,
            ny,
            data: vec![fill; nx * ny],
        }
    }

    pub fn like<U: Clone>(&self, fill: U) -> Grid<U> {
        Grid::new(self.x0, self.y0, self.cell, self.nx, self.ny, fill)
    }

    pub fn index_of(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let i = ((x - self.x0) / self.cell).floor();
        let j = ((y - self.y0) / self.cell).floor();
        if i < 0.0 || j < 0.0 {
            return None;
        }
        let (i, j) = (i as usize, j as usize);
        (i < self.nx && j < self.ny).then_some((i, j))
    }

    pub fn get(&self, i: usize, j: usize) -> &T {
        &self.data[j * self.nx + i]
    }

    pub fn get_mut(&mut self, i: usize, j: usize) -> &mut T {
        &mut self.data[j * self.nx + i]
    }

    pub fn at(&self, x: f64, y: f64) -> Option<&T> {
        self.index_of(x, y).map(|(i, j)| self.get(i, j))
    }

    pub fn center(&self, i: usize, j: usize) -> (f64, f64) {
        (
            self.x0 + (i as f64 + 0.5) * self.cell,
            self.y0 + (j as f64 + 0.5) * self.cell,
        )
    }

    /// Сусіди в межах радіуса `r` клітинок (без самої клітинки).
    pub fn neighbors(
        &self,
        i: usize,
        j: usize,
        r: usize,
    ) -> impl Iterator<Item = (usize, usize)> + '_ {
        let i0 = i.saturating_sub(r);
        let j0 = j.saturating_sub(r);
        let i1 = (i + r).min(self.nx - 1);
        let j1 = (j + r).min(self.ny - 1);
        (j0..=j1)
            .flat_map(move |jj| (i0..=i1).map(move |ii| (ii, jj)))
            .filter(move |&(ii, jj)| ii != i || jj != j)
    }
}

/// Зв'язні компоненти (8-зв'язність) клітинок, для яких `mask` істинна.
pub fn components(mask: &Grid<bool>) -> Vec<Vec<(usize, usize)>> {
    let mut seen = mask.like(false);
    let mut out = Vec::new();
    for j in 0..mask.ny {
        for i in 0..mask.nx {
            if !*mask.get(i, j) || *seen.get(i, j) {
                continue;
            }
            let mut comp = Vec::new();
            let mut stack = vec![(i, j)];
            *seen.get_mut(i, j) = true;
            while let Some((a, b)) = stack.pop() {
                comp.push((a, b));
                let ns: Vec<_> = mask.neighbors(a, b, 1).collect();
                for (c, d) in ns {
                    if *mask.get(c, d) && !*seen.get(c, d) {
                        *seen.get_mut(c, d) = true;
                        stack.push((c, d));
                    }
                }
            }
            out.push(comp);
        }
    }
    out
}

/// Довжина, ширина (за головними осями) і напрямок (градуси від осі x) набору точок.
pub fn principal_extent(pts: &[(f64, f64)]) -> (f64, f64, f64) {
    let n = pts.len().max(1) as f64;
    let (mx, my) = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
    let (mx, my) = (mx / n, my / n);
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for p in pts {
        let (dx, dy) = (p.0 - mx, p.1 - my);
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let angle = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let (c, s) = (angle.cos(), angle.sin());
    let (mut a0, mut a1, mut b0, mut b1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for p in pts {
        let (dx, dy) = (p.0 - mx, p.1 - my);
        let u = dx * c + dy * s;
        let v = -dx * s + dy * c;
        a0 = a0.min(u);
        a1 = a1.max(u);
        b0 = b0.min(v);
        b1 = b1.max(v);
    }
    (a1 - a0, b1 - b0, angle.to_degrees())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_and_components() {
        let mut g = Grid::new(0.0, 0.0, 1.0, 10, 10, false);
        assert_eq!(g.index_of(2.5, 3.5), Some((2, 3)));
        assert_eq!(g.index_of(-0.1, 3.0), None);
        for i in 0..5 {
            *g.get_mut(i, 1) = true;
        }
        *g.get_mut(8, 8) = true;
        let c = components(&g);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn extent_of_line() {
        let pts: Vec<_> = (0..11).map(|i| (i as f64, 0.0)).collect();
        let (l, w, a) = principal_extent(&pts);
        assert!((l - 10.0).abs() < 1e-9 && w < 1e-9 && a.abs() < 1e-6);
    }
}
