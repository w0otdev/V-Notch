using VNotch.Interop;

namespace VNotch.Services.Clipboard;

/// <summary>Selection policy independent of realized WPF card containers.</summary>
internal sealed class ClipboardSelectionModel<T> where T : class
{
    private readonly HashSet<T> _seed = [];
    private readonly HashSet<T> _targets = [];
    internal T? Anchor { get; private set; }
    internal bool Modified { get; private set; }
    internal IReadOnlySet<T> Targets => _targets;

    internal void BeginLasso(IEnumerable<T> selected, bool extend)
    {
        _seed.Clear();
        if (extend) _seed.UnionWith(selected);
        ResetLassoTargets();
    }

    internal void ResetLassoTargets()
    {
        _targets.Clear();
        _targets.UnionWith(_seed);
    }

    internal void IncludeRange(IList<T> items, int first, int last)
    {
        var req = new M08Native.VnClipboardSelectionReq
        {
            Op = 0,
            ItemCount = items.Count,
            FirstOrAnchor = first,
            LastOrIndex = last,
        };
        var resp = M08Native.EvalSelection(ref req);
        for (int i = resp.StartOrFirst; i <= resp.EndOrLast; i++) _targets.Add(items[i]);
    }

    internal IReadOnlySet<T> Select(IList<T> items, IEnumerable<T> selected, T item,
        bool control, bool shift, bool anyModifier)
    {
        if (!shift && !control)
        {
            bool alreadySelected = false;
            int selectedCount = 0;
            foreach (var current in selected)
            {
                selectedCount++;
                if (!alreadySelected && EqualityComparer<T>.Default.Equals(current, item))
                    alreadySelected = true;
                if (alreadySelected && selectedCount > 1)
                    break;
            }
            Modified = anyModifier || selectedCount > 1;
            if (!alreadySelected)
            {
                _targets.Clear();
                _targets.Add(item);
                Anchor = item;
                return _targets;
            }
        }

        _targets.Clear();
        _targets.UnionWith(selected);
        Modified = anyModifier || _targets.Count > 1;
        int anchorIdx = (shift && Anchor != null) ? items.IndexOf(Anchor) : -1;
        int itemIdx = (shift && Anchor != null) ? items.IndexOf(item) : -1;
        uint flags = (shift ? 1u : 0u)
            | (Anchor != null ? 2u : 0u)
            | (control ? 4u : 0u)
            | (_targets.Contains(item) ? 8u : 0u);
        var req = new M08Native.VnClipboardSelectionReq
        {
            Op = 1,
            FirstOrAnchor = anchorIdx,
            LastOrIndex = itemIdx,
            Flags = flags,
        };
        var resp = M08Native.EvalSelection(ref req);
        if (resp.Action == 1)
        {
            IncludeRange(items, resp.StartOrFirst, resp.EndOrLast);
        }
        else if (resp.Action == 2)
        {
            if (!_targets.Remove(item)) _targets.Add(item);
        }
        else if (resp.Action == 3)
        {
            _targets.Clear();
            _targets.Add(item);
        }
        Anchor = item;
        return _targets;
    }

    internal void EndLasso() { _seed.Clear(); _targets.Clear(); }
    internal void Remove(T item)
    {
        _seed.Remove(item);
        _targets.Remove(item);
        if (Anchor != null && EqualityComparer<T>.Default.Equals(Anchor, item))
            Anchor = null;
    }
    internal void Reset() { EndLasso(); Anchor = null; Modified = false; }
}
