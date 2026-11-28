// Shared Node/ASAR cases. Each adapter supplies its normal plan and execution oracle.
pub fn check_boundaries(
    key: &str,
    menu: &str,
    mut check: impl FnMut(
        &str,
        &[(&str, &str)],
        &[(&str, &str)],
        serde_json::Value,
        serde_json::Value,
    ) -> bool,
) {
    use serde_json::json;

    let config = format!("module.exports={{label:'{key}'}};");
    let view = format!("exports.menu={{label:'{menu}',title:'{menu}'}};");
    let local = format!("const local={{label:'{menu}',title:'{menu}'}};");
    let verify =
        format!("const t={{'{key}':17}};return [t[cfg.label]??null,Object.hasOwn(t,cfg.label)]");
    let publish = "globalThis.pluginConfiguration=require('./cfg.cjs');";
    let publish_literal = format!("globalThis.pluginConfiguration={{label:'{key}'}};");
    for (name, init, helper, loader) in [
        (
            "implicit_global",
            publish,
            "",
            "const cfg=pluginConfiguration;",
        ),
        (
            "implicit_global_literal",
            &publish_literal,
            "",
            "const cfg=pluginConfiguration;",
        ),
        (
            "direct_import",
            "",
            "",
            "const cfg=require('../../cfg.cjs');",
        ),
        (
            "helper_callback",
            "",
            "module.exports=cb=>cb(require('../../cfg.cjs'));",
            "const load=require('./helper.cjs');let cfg;load(v=>cfg=v);",
        ),
        (
            "method_callback",
            "",
            "exports.withConfig=cb=>cb(require('../../cfg.cjs'));",
            "const h=require('./helper.cjs');let cfg;h.withConfig(v=>cfg=v);",
        ),
        (
            "factory_method_callback",
            "",
            "module.exports=()=>({withValue:cb=>cb(require('../../cfg.cjs'))});",
            "const factory=require('./helper.cjs');let cfg;factory().withValue(v=>cfg=v);",
        ),
        (
            "assign_into_supplied_target",
            "",
            "const c=require('../../cfg.cjs');exports.fill=target=>{Object.assign(target,c);};",
            "const cfg={};require('./helper.cjs').fill(cfg);",
        ),
        (
            "assign_chain_via_alias",
            "",
            "const c=require('../../cfg.cjs'),assign=Object.assign;exports.fill=t=>{const intermediate={};assign(intermediate,c);assign(t,{extra:1},intermediate);};",
            "const cfg={},alias=cfg;require('./helper.cjs').fill(alias);",
        ),
        (
            "assign_function_own_fields",
            "",
            "const c=require('../../cfg.cjs');function f(){return require('../../view.cjs').menu;}Object.assign(f,c);exports.fill=t=>{Object.assign(t,f);};",
            "const cfg={};require('./helper.cjs').fill(cfg);",
        ),
        (
            "reflect_apply_supplied_callback",
            "",
            "const c=require('../../cfg.cjs');exports.run=cb=>{Reflect.apply(cb,null,[c]);};",
            "let cfg;require('./helper.cjs').run(x=>cfg=x);",
        ),
        (
            "array_for_each_supplied_callback",
            "",
            "const c=require('../../cfg.cjs');exports.run=cb=>{[c].forEach(cb);};",
            "let cfg;require('./helper.cjs').run(x=>cfg=x);",
        ),
    ] {
        let entry = format!(
            "{init}const plugin=require('./node_modules/reader/index.cjs');const view=require('./view.cjs').menu;{local}console.log(JSON.stringify([...plugin.run(),local.label,local.title,view.label,view.title]));"
        );
        for size in [2_097_151, 2_097_152, 2_097_153] {
            let mut plugin = format!("{loader}exports.run=()=>{{{verify}}};/*");
            plugin.push_str(&" ".repeat(size - plugin.len() - 2));
            plugin.push_str("*/");
            let conservative = check(
                &format!("{name}_{size}"),
                &[
                    ("main.cjs", &entry),
                    ("cfg.cjs", &config),
                    ("view.cjs", &view),
                    ("node_modules/reader/index.cjs", &plugin),
                    ("node_modules/reader/helper.cjs", helper),
                ],
                &[],
                json!([17, true, menu, menu, menu, menu]),
                json!([17, true, "新建对话", "新建对话", "新建对话", "新建对话"]),
            );
            assert!(!conservative, "{name}, {size} bytes");
        }
    }

    // A lexical binding shadows the realm property. Both local and exported UI stay eligible.
    let entry = format!(
        "globalThis.pluginConfiguration={{label:'{menu}'}};const read=require('./node_modules/reader/index.cjs');console.log(JSON.stringify([...read(),globalThis.pluginConfiguration.label]));"
    );
    let reader = format!("const pluginConfiguration=require('../../cfg.cjs');module.exports=()=>{{const cfg=pluginConfiguration;{verify}}};");
    check(
        "shadowed_global",
        &[
            ("main.cjs", &entry),
            ("cfg.cjs", &config),
            ("node_modules/reader/index.cjs", &reader),
        ],
        &[],
        json!([17, true, menu]),
        json!([17, true, "新建对话"]),
    );

    // Separate archives ensure one correctly resolved consumer cannot hide a lost load edge.
    for path in ["reader.txt", "reader.css", "reader.cts", "README"] {
        let entry = format!("const read=require('./{path}');{local}console.log(JSON.stringify([...read(),local.label,local.title]));");
        let reader = format!("const cfg=require('./cfg.cjs');module.exports=()=>{{{verify}}};");
        check(
            path,
            &[("main.cjs", &entry), ("cfg.cjs", &config), (path, &reader)],
            &[],
            json!([17, true, menu, menu]),
            json!([17, true, "新建对话", "新建对话"]),
        );
    }
    for (name, access) in [
        ("direct_module_require", "other.require('./cfg.cjs')"),
        (
            "call_module_require",
            "module.require.call(other,'./cfg.cjs')",
        ),
        (
            "bind_module_require",
            "module.require.bind(other)('./cfg.cjs')",
        ),
        (
            "resolve_paths",
            "require(require.resolve('pkg',{paths:[require('node:path').join(__dirname,'sub')]}))",
        ),
    ] {
        let entry = format!("const other=require('./sub/owner.cjs'), cfg={access};{local}const read=()=>{{{verify}}};console.log(JSON.stringify([...read(),local.label,local.title]));");
        check(
            name,
            &[
                ("main.cjs", &entry),
                ("cfg.cjs", "module.exports={label:'unused'};"),
                ("sub/cfg.cjs", &config),
                ("sub/owner.cjs", "module.exports=module;"),
                (
                    "node_modules/pkg/index.js",
                    "module.exports={label:'unused'};",
                ),
                (
                    "sub/node_modules/pkg/index.js",
                    "module.exports=require('../../cfg.cjs');",
                ),
            ],
            &[],
            json!([17, true, menu, menu]),
            json!([17, true, "新建对话", "新建对话"]),
        );
    }

    // Reading an argv index as the module name must protect the omitted reader's inputs
    // without protecting that index on the unrelated array used to display the local menu.
    let entry = format!("const read=require(process.argv[2]||'./reader.cjs');{local}console.log(JSON.stringify([...read(),local.label,local.title]));");
    let reader = format!("const cfg=require('./cfg.cjs');module.exports=()=>{{{verify}}};");
    assert!(check(
        "unpacked_argv_default",
        &[("main.cjs", &entry), ("cfg.cjs", &config)],
        &[("reader.cjs", &reader)],
        json!([17, true, menu, menu]),
        json!([17, true, "新建对话", "新建对话"])
    ));
    let entry = format!("const cfg=require('./cfg.cjs');process.argv[2]=cfg.label;const table={{'{key}':17}};{local}console.log(JSON.stringify([table[process.argv[2]],Object.hasOwn(table,process.argv[2]),local.label,local.title]));");
    check(
        "mutable_argv",
        &[("main.cjs", &entry), ("cfg.cjs", &config)],
        &[],
        json!([17, true, menu, menu]),
        json!([17, true, "新建对话", "新建对话"]),
    );
}
