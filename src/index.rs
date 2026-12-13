//! Compact lookup tables for small, transient device and PID sets.
//! Sorted storage avoids allocating a tree for every process group every second.
#[derive(Clone, Debug)]
pub struct Index<K, V>(Vec<(K, V)>);
impl<K, V> Default for Index<K, V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<K: Ord, V> Index<K, V> {
    pub fn new() -> Self {
        Self::default()
    }
    fn locate<Q: Ord + ?Sized>(&self, k: &Q) -> Result<usize, usize>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.0.binary_search_by(|x| x.0.borrow().cmp(k))
    }
    pub fn get<Q: Ord + ?Sized>(&self, k: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.locate(k).ok().map(|i| &self.0[i].1)
    }
    pub fn get_mut<Q: Ord + ?Sized>(&mut self, k: &Q) -> Option<&mut V>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.locate(k).ok().map(|i| &mut self.0[i].1)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
    pub fn contains_key<Q: Ord + ?Sized>(&self, k: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
    {
        self.locate(k).is_ok()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn insert(&mut self, k: K, v: V) {
        match self.locate(&k) {
            Ok(i) => self.0[i].1 = v,
            Err(i) => self.0.insert(i, (k, v)),
        }
    }
    pub fn ensure(&mut self, k: K) -> &mut V
    where
        V: Default,
    {
        let i = match self.locate(&k) {
            Ok(i) => i,
            Err(i) => {
                self.0.insert(i, (k, V::default()));
                i
            }
        };
        &mut self.0[i].1
    }
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.iter().map(|r| &r.1)
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.0.iter_mut().map(|r| &mut r.1)
    }
}
impl<K, V> IntoIterator for Index<K, V> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
#[test]
fn ordered_replacement() {
    let mut index = Index::new();
    index.insert(7, 4u32);
    index.insert(4, 11);
    index.insert(7, 8);
    *index.ensure(4) += 1;
    assert_eq!(index.into_iter().collect::<Vec<_>>(), [(4, 12), (7, 8)]);
}
