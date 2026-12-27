package marshalpolicy

import (
	j "encoding/json"
	"encoding/xml"
	"io"
)

func encode(w io.Writer, v Record, ref *Record, doc Document, pub Public, custom Custom) {
	j.Marshal(v)
	j.MarshalIndent(ref, "", "  ")
	j.Marshal(doc)
	j.Marshal(pub)
	j.Marshal(custom)
	j.Marshal(&Record{})
	j.Marshal([]Record{v})
	j.Marshal(v) // #nosec G117
	j.NewEncoder(w).Encode(v)
	enc := j.NewEncoder(w)
	enc.Encode(doc)
	xml.Marshal(v)
	xml.Marshal(doc)
	j.Unmarshal(nil, &v)
}
