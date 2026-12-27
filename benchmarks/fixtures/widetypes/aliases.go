package client

type (
	Line       = int
	Item       = Line
	Row        = Item
	Record     = Row
	Batch      = Record
	Page       = Batch
	Volume     = Page
	Collection = Volume
	Section    = Collection
	Group      = Section
	Shelf      = Group
	Store      = Shelf
	Region     = Store
	Zone       = Region
	Cluster    = Zone
	Registry   = Cluster
	Snapshot   = Registry
	Revision   = Snapshot
)

func aliasChain(n Revision) int  { return int(n) }
func aliasTarget(n int) Revision { return Revision(n) }
