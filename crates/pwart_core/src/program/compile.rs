//! Puts values into registers, in the order in which they are computed.

use super::{
    Instruction, MAX_INSTRUCTIONS, Operation, ProgramError, REGISTERS,
    parse::{Node, NodeId, Parsed},
};

/// Returns the instructions, and the constants that they load after the parameters.
pub(super) fn compile(parsed: &Parsed) -> Result<(Vec<Instruction>, Vec<[f32; 4]>), ProgramError> {
    let fail = |message: &str| ProgramError {
        line: 1,
        message: message.into(),
    };
    // The last node that needs each one. Goes backwards, so values that nobody needs do
    // not keep others alive.
    let count = parsed.result + 1;
    let mut last_use: Vec<Option<NodeId>> = vec![None; count];
    last_use[parsed.result] = Some(count);
    for index in (0..count).rev() {
        if last_use[index].is_none() {
            continue;
        }
        if let Node::Compute(_, args, _) = parsed.nodes[index] {
            for arg in args {
                last_use[arg].get_or_insert(index);
            }
        }
    }

    let mut constants = Vec::new();
    let mut instructions = Vec::new();
    let mut register_of = vec![0_u8; count];
    // The position is in the first one from the beginning.
    let mut owner: [Option<NodeId>; REGISTERS] = [None; REGISTERS];
    owner[0] = Some(0);
    for index in 0..count {
        if last_use[index].is_none() && index != 0 {
            continue;
        }
        let (operation, args, parts) = match parsed.nodes[index] {
            Node::Position => continue,
            Node::Param(param) => (Operation::Load, [param as u8, 0, 0, 0], 0),
            Node::Constant(bits) => {
                constants.push(bits.map(f32::from_bits));
                let place = parsed.params.len() + constants.len() - 1;
                // Fewer than 256, or there would be too many instructions as well.
                (Operation::Load, [place as u8, 0, 0, 0], 0)
            }
            Node::Compute(operation, args, parts) => {
                (operation, args.map(|arg| register_of[arg]), parts)
            }
        };
        // Whatever is needed for the last time now makes room for the result.
        for place in &mut owner {
            if place.is_some_and(|node| last_use[node].is_none_or(|last| last <= index)) {
                *place = None;
            }
        }
        let Some(free) = owner.iter().position(Option::is_none) else {
            return Err(fail("too many values are needed at the same time"));
        };
        owner[free] = Some(index);
        register_of[index] = free as u8;
        instructions.push(Instruction {
            operation,
            target: free as u8,
            args,
            parts,
        });
        if instructions.len() > MAX_INSTRUCTIONS
            || parsed.params.len() + constants.len() > MAX_INSTRUCTIONS
        {
            return Err(fail("the program is too long"));
        }
    }
    Ok((instructions, constants))
}
