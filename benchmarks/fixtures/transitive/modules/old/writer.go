package journal

type Writer struct{}

func (Writer) Flush() int     { return 0 }
func (Writer) Pending() error { return nil }
