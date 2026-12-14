import ctypes
from ctypes import wintypes
import json
import sys
from time import monotonic

from windows_mcp import uia
from windows_mcp.uia.core import _AutomationClient


user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.GetAncestor.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetAncestor.restype = wintypes.HWND
user32.GetPropW.argtypes = [wintypes.HWND, wintypes.LPCWSTR]
user32.GetPropW.restype = wintypes.HANDLE
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsIconic.argtypes = [wintypes.HWND]
user32.GetLastActivePopup.argtypes = [wintypes.HWND]
user32.GetLastActivePopup.restype = wintypes.HWND

types = uia.ControlType
patterns = uia.PatternId
TEXT = {types.EditControl, types.DocumentControl}
INVOKE = (patterns.InvokePattern, patterns.SelectionItemPattern, patterns.TogglePattern,
          patterns.ExpandCollapsePattern)
ROLES = {
    **dict.fromkeys(TEXT, "文本"),
    **dict.fromkeys((types.ButtonControl, types.MenuItemControl, types.HyperlinkControl,
                     types.SplitButtonControl), "按钮"),
    **dict.fromkeys((types.RadioButtonControl, types.ListItemControl, types.TabItemControl,
                     types.TreeItemControl, types.DataItemControl), "选项"),
    types.CheckBoxControl: "复选框",
    types.ComboBoxControl: "下拉框",
    types.TextControl: "标签",
    types.StatusBarControl: "状态栏",
}


class Rejected(Exception):
    pass


def check_target(binding):
    hwnd = binding["hwnd"]
    pid = wintypes.DWORD()
    thread = user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    if (thread != binding["thread"] or pid.value != binding["pid"]
            or user32.GetPropW(hwnd, binding["property"]) != binding["token"]
            or not user32.IsWindowVisible(hwnd) or user32.IsIconic(hwnd)):
        raise Rejected("desktop_target", "目标窗口已经变化，请在侧栏重新选择。")
    popup = user32.GetLastActivePopup(hwnd)
    if popup and popup != hwnd and user32.IsWindowVisible(popup):
        raise Rejected("desktop_dialog", "请在原窗口处理对话框，再交给 Agent。")


def in_target(node, binding):
    handle = node.NativeWindowHandle
    return (node.ProcessId == binding["pid"] and not node.IsPassword
            and (not handle or user32.GetAncestor(handle, 2) == binding["hwnd"]))


def describe(node):
    kind = node.ControlType
    role = ROLES.get(kind)
    actions = {}
    value = None
    if kind in TEXT:
        pattern = node.GetPattern(patterns.ValuePattern)
        view = node.GetPattern(patterns.TextPattern)
        if view:
            value = view.DocumentRange.GetText(280)
        elif pattern:
            value = pattern.Value[:280]
        if pattern and not pattern.IsReadOnly:
            actions["setText"] = patterns.ValuePattern
    elif role:
        for candidate in INVOKE:
            if node.GetPattern(candidate):
                actions["invoke"] = candidate
                break
    if kind in TEXT or kind in (types.PaneControl, types.ListControl, types.TreeControl,
                                 types.DataGridControl, types.TableControl):
        scroll = node.GetPattern(patterns.ScrollPattern)
        if scroll and scroll.VerticallyScrollable:
            actions["scroll"] = patterns.ScrollPattern
    if not node.IsEnabled:
        actions.clear()
    if not role and not actions:
        return None
    name = "文本" if kind in TEXT else node.Name.strip()[:64]
    if not (name or value or actions):
        return None
    return kind, role or "可滚动区域", name, value, actions


def scan(root, binding, expected=None):
    stack = [(root, 0)]
    seen = set()
    deadline = monotonic() + 0.85
    controls, keys = [], []
    while stack and len(seen) < 180 and len(keys) < 32 and monotonic() < deadline:
        node, depth = stack.pop()
        if depth and (sibling := node.GetNextSiblingControl()):
            stack.append((sibling, depth))
        if not in_target(node, binding):
            continue
        runtime = tuple(node.GetRuntimeId())
        if not runtime or runtime in seen:
            continue
        seen.add(runtime)
        if depth < 12 and (child := node.GetFirstChildControl()):
            stack.append((child, depth + 1))
        if node.IsOffscreen or (expected and list(runtime) != expected["runtime"]):
            continue
        if not (desc := describe(node)):
            continue
        kind, role, name, value, actions = desc
        key = {"runtime": list(runtime), "kind": kind, "actions": actions}
        if expected:
            return (node, actions) if key == expected else None
        keys.append(key)
        controls.append(dict(element=len(keys), role=role, name=name, value=value, actions=list(actions)))
    return None if expected else (controls, keys)


def run(request):
    if request["action"] == "probe":
        uia.GetRootControl()
        reply(1, ok=True)
        return
    binding = request["binding"]
    check_target(binding)
    root = uia.ControlFromHandle(binding["hwnd"])
    action = request["action"]
    if action == "capture":
        # 画面无法像控件正文那样逐个过滤；可见密码控件所在窗口交回用户。
        condition = uia.CreateAndCondition(
            uia.CreatePropertyCondition(uia.PropertyId.IsPasswordProperty, True),
            uia.CreatePropertyCondition(uia.PropertyId.IsOffscreenProperty, False),
        )
        if root.Element.FindFirst(uia.TreeScope.TreeScope_Subtree, condition):
            raise Rejected("desktop_control", "该窗口含有可见的密码控件，请在原窗口接管。")
        reply(1, ok=True)
        return
    result = scan(root, binding, request.get("elementKey"))
    check_target(binding)
    if action == "observe":
        controls, keys = result
        if not controls:
            raise Rejected("desktop_control", "窗口没有可识别的控件，请在原窗口接管。")
        reply(1, ok=True, controls=controls, elementKeys=keys)
        return
    if not result:
        raise Rejected("desktop_control", "控件已变化，请重新观察窗口。")
    node, actions = result
    operation = actions.get(action)
    if operation is None or (action == "setText" and (len(request["value"]) > 4000 or "\0" in request["value"])):
        raise Rejected("desktop_control", "该控件不支持此操作。")
    # Windows 默认在调用控件动作前切换焦点。只调整当前适配进程的 UIA 客户端。
    _AutomationClient.instance().IUIAutomation.AutoSetFocus = False
    reply(1, prepared=True)
    confirmation = json.loads(sys.stdin.readline())
    if confirmation != {"id": 2, "apply": True}:
        return
    check_target(binding)
    if not in_target(node, binding) or not node.IsEnabled or node.IsOffscreen:
        raise Rejected("desktop_control", "控件已变化，请重新观察窗口。")
    pattern = node.GetPattern(operation)
    check_target(binding)
    if operation == patterns.ValuePattern and pattern and not pattern.IsReadOnly:
        pattern.SetValue(request["value"], waitTime=0)
    elif operation == patterns.ScrollPattern and pattern and pattern.VerticallyScrollable:
        amount = uia.ScrollAmount.SmallIncrement if request["down"] else uia.ScrollAmount.SmallDecrement
        pattern.Scroll(uia.ScrollAmount.NoAmount, amount, waitTime=0)
    elif operation == patterns.ExpandCollapsePattern and pattern:
        if pattern.ExpandCollapseState == uia.ExpandCollapseState.Collapsed:
            pattern.Expand(waitTime=0)
        else:
            pattern.Collapse(waitTime=0)
    elif pattern and operation in INVOKE[:3]:
        method = {patterns.InvokePattern: "Invoke", patterns.SelectionItemPattern: "Select",
                  patterns.TogglePattern: "Toggle"}[operation]
        getattr(pattern, method)(waitTime=0)
    else:
        raise Rejected("desktop_control", "该控件目前无法操作。")
    reply(2, ok=True, accepted=True)


def reply(identifier, **fields):
    global reply_id
    print(json.dumps(dict(id=identifier, **fields), ensure_ascii=False), flush=True)
    reply_id = identifier + 1


# 私有管道只接受宿主构造的一次请求。用户或模型无法传入进程参数和窗口句柄。
reply_id = 1
try:
    run(json.loads(sys.stdin.readline()))
except Rejected as error:
    code, message = error.args
    reply(reply_id, ok=False, code=code, message=message)
except Exception:
    reply(reply_id, ok=False, code="desktop_control", message="Windows-MCP 未能核对该控件，请在原窗口确认。")
